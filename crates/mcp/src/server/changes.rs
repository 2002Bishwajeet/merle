//! The tools agents change mail with (#386): each off until the user switches it on for an
//! account, limited per agent, logged with the messages' state before and after, and undoable.
//! They queue the app's own actions, so they work offline; nothing they do deletes mail.

use std::collections::BTreeMap;
use std::time::SystemTime;

use engine::{
    AccountId, Action, AgentTool, Agents, Category, Connect, Flags, Mailbox, MailboxRole, Messages, SNOOZED,
    StoreMode, holds_junk,
};
use mail_store::{
    AGENT_CHANGES_PER_DAY, AGENT_CHANGES_PER_MINUTE, AgentChange, ChangeRefused, LoggedChange, Store, Undone,
};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    AGENTS_OFF, MailServer, Places, Reply, Touched, agent, date, places, pretty, store_failed, stored,
    touched, visible,
};

/// The most messages one change takes.
const CHANGE_MAX_MESSAGES: usize = 50;
const KEYWORD_MAX_CHARS: usize = 64;
/// Keywords that file a message as junk or not, on servers and in other clients, and the one a
/// snooze keeps.
const RESERVED_KEYWORDS: [&str; 7] = [
    "$Junk",
    "$NotJunk",
    "Junk",
    "NonJunk",
    "NotJunk",
    "$Phishing",
    SNOOZED,
];
/// RFC 9051 atom-specials besides space and controls: a keyword is an atom.
const ATOM_SPECIALS: &str = "(){%*\"\\]";

/// Message ids, as search returns them.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ChangeArgs {
    /// Message ids, as search returns them: at most 50.
    ids: Vec<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct KeywordArgs {
    /// Message ids, as search returns them: at most 50.
    ids: Vec<u64>,
    /// A user keyword (a tag), such as "Receipts": at most 64 ASCII letters, digits or
    /// punctuation, without spaces or ( ) { } % * " \ ]. System flags and junk keywords are
    /// refused.
    keyword: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MoveArgs {
    /// Message ids, as search returns them: at most 50.
    ids: Vec<u64>,
    /// The mailbox to move them to, by name as list_mailboxes shows it, in each message's own
    /// account; "archive" is each account's Archive mailbox. Never Junk, Sent or Trash.
    to: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UndoArgs {
    /// The change, as the tool that made it returned it.
    change: u64,
}

/// What a change does to each message.
enum Change {
    Flag { mode: StoreMode, flags: Flags },
    Move(Target),
}

/// Where a move puts messages, in each message's account.
enum Target {
    Named(String),
    Role(MailboxRole),
}

/// A refusal agents can tell apart by its `refused` reason, from a fixed set (ADR-0008, typed
/// output spaces), with a message saying why.
fn refused(reason: &str, message: &str) -> String {
    json!({ "refused": reason, "message": message }).to_string()
}

fn flags(seen: bool, flagged: bool, keywords: Vec<String>) -> Flags {
    Flags {
        seen,
        flagged,
        keywords,
        ..Flags::default()
    }
}

fn flag(mode: StoreMode, flags: Flags) -> Change {
    Change::Flag { mode, flags }
}

/// One of the messages a change covers, as the action log keeps it.
fn state(id: u64, account: AccountId, mailbox: &str, flags: &Flags) -> Value {
    json!({
        "id": id,
        "account": account.0,
        "mailbox": mailbox,
        "read": flags.seen,
        "flagged": flags.flagged,
        "keywords": flags.keywords,
    })
}

/// What [`state`] keeps of where a message was.
#[derive(Deserialize)]
struct Place {
    account: u64,
    mailbox: String,
}

/// Whether the user still lets agents make `change`, so that they may take it back: its tool is on
/// for the account of every message, and agents see the mailbox each goes back to and, but for
/// Trash, the one it is in.
fn still_allowed(agents: &Agents, places: &Places, change: &LoggedChange) -> bool {
    let (Some(tool), Ok(before), Ok(after)) = (
        AgentTool::from_key(&change.tool),
        serde_json::from_str::<Vec<Place>>(&change.before),
        serde_json::from_str::<Vec<Place>>(&change.after),
    ) else {
        return false;
    };
    let sees = |place: &Place| {
        let account = AccountId(place.account);
        let purpose = places
            .values()
            .find(|(of, mailbox)| *of == account && mailbox.name == place.mailbox)
            .and_then(|(_, mailbox)| mailbox.purpose());
        agents.allows_tool(account, tool) && agents.sees_mailbox(account, &place.mailbox, purpose)
    };
    before.iter().all(sees) && (tool == AgentTool::Trash || after.iter().all(sees))
}

/// Refuses anything but a user keyword: never a system flag such as `\Deleted`, nor a keyword
/// that files mail as junk.
fn check_keyword(keyword: &str) -> Result<(), String> {
    if keyword.starts_with('\\') {
        return Err(refused(
            "system_flag",
            "Agents may set only user keywords, not system flags; mark_read and flag set \\Seen and \\Flagged.",
        ));
    }
    let atom = !keyword.is_empty()
        && keyword.len() <= KEYWORD_MAX_CHARS
        && keyword
            .chars()
            .all(|c| c.is_ascii_graphic() && !ATOM_SPECIALS.contains(c));
    if !atom {
        return Err(refused(
            "bad_keyword",
            "A keyword is at most 64 ASCII letters, digits or punctuation, without spaces or ( ) { } % * \" \\ ].",
        ));
    }
    let of_a_category = Category::BUILT_IN
        .iter()
        .filter_map(|category| category.keyword())
        .any(|reserved| reserved.eq_ignore_ascii_case(keyword));
    if of_a_category
        || RESERVED_KEYWORDS
            .iter()
            .any(|reserved| reserved.eq_ignore_ascii_case(keyword))
    {
        return Err(refused(
            "reserved_keyword",
            "Agents may not set or clear junk keywords, the snooze keyword or a category's.",
        ));
    }
    Ok(())
}

/// The mailbox `target` names in `account`, and its name, while agents may move mail there with
/// `tool`: a move only to a mailbox agents see, never into Junk, Sent or Trash; a trash only into Trash.
fn target<'a>(
    agents: &Agents,
    places: &'a Places,
    account: AccountId,
    target: &Target,
    tool: AgentTool,
) -> Result<(engine::MailboxId, &'a str), String> {
    let in_account = || places.iter().filter(|(_, (a, ..))| *a == account);
    let found = match target {
        Target::Named(name) => in_account().find(|(_, (_, m))| m.name == *name).or_else(|| {
            name.eq_ignore_ascii_case("archive")
                .then(|| in_account().find(|(_, (_, m))| m.role == Some(MailboxRole::Archive)))
                .flatten()
        }),
        Target::Role(role) => in_account().find(|(_, (_, m))| m.role == Some(*role)),
    };
    let unseen = || {
        refused(
            "no_visible_mailbox",
            &format!(
                "Account {} has no mailbox by that name that agents may see.",
                account.0
            ),
        )
    };
    let Some((id, (_, mailbox))) = found else {
        return Err(match target {
            Target::Role(role) => refused(
                "no_visible_mailbox",
                &format!("Account {} has no {role:?} mailbox.", account.0),
            ),
            Target::Named(_) => unseen(),
        });
    };
    let (name, purpose) = (&mailbox.name, mailbox.purpose());
    if tool == AgentTool::Trash {
        return Ok((*id, name));
    }
    if !agents.sees_mailbox(account, name, purpose) {
        return Err(unseen());
    }
    if holds_junk(name, purpose) {
        return Err(refused("junk", "Agents may not move mail into Junk."));
    }
    if purpose == Some(MailboxRole::Sent) {
        return Err(refused(
            "sent",
            "Agents may not move mail into Sent: what is there counts as written by the user.",
        ));
    }
    if purpose == Some(MailboxRole::Trash) {
        return Err(refused(
            "use_trash",
            "Move to Trash with the trash tool, which the user switches on apart.",
        ));
    }
    Ok((*id, name))
}

impl<C: Connect> MailServer<C> {
    /// What agents may do, for a change: only while the settings are followed and agents are on.
    fn change_access(&self, store: &Store) -> Result<Agents, String> {
        if !self.follow_settings {
            return Err(refused(
                "tool_off",
                "Changing mail is off. The user can switch each change on per account in the app's Settings.",
            ));
        }
        let agents = store.settings().map_err(store_failed)?.agents;
        if !agents.enabled {
            return Err(refused("agents_off", AGENTS_OFF));
        }
        Ok(agents)
    }

    /// The change tools agents may use on at least one account they see.
    pub(super) fn change_tools_on(&self, store: &Store) -> Vec<AgentTool> {
        let Ok(agents) = self.change_access(store) else {
            return Vec::new();
        };
        AgentTool::ALL
            .iter()
            .copied()
            .filter(|&tool| {
                agents
                    .tools
                    .iter()
                    .any(|a| a.tool == tool && agents.sees_account(a.account))
            })
            .collect()
    }

    /// Makes `change` with `tool` to the messages `ids`, through the store's queue, and logs it.
    fn change(&self, tool: AgentTool, ids: &[u64], change: &Change) -> Reply {
        if !(1..=CHANGE_MAX_MESSAGES).contains(&ids.len()) {
            return Err(refused(
                "too_many_messages",
                &format!("Give between 1 and {CHANGE_MAX_MESSAGES} message ids."),
            ));
        }
        let mut store = self.store();
        let places = places(&store).map_err(store_failed)?;
        let agents = self.change_access(&store)?;
        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let mut groups: BTreeMap<(u64, u64), (Messages, Option<&str>)> = BTreeMap::new();
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for id in ids {
            let message = stored(&store, id).map_err(|why| refused("no_such_message", &why))?;
            let place = places.get(&message.mailbox);
            let (Some((account, Mailbox { name, .. })), true) =
                (place, visible(&store, Some(&agents), &message, &places))
            else {
                return Err(refused("no_such_message", &super::no_message(id)));
            };
            let account = *account;
            if !agents.allows_tool(account, tool) {
                return Err(refused(
                    "tool_off",
                    &format!(
                        "{} is off for account {}. The user can switch it on in the app's Settings, Agents.",
                        tool.key(),
                        account.0
                    ),
                ));
            }
            let validity = store
                .mailboxes(account)
                .map_err(store_failed)?
                .into_iter()
                .find(|(mailbox, _)| *mailbox == message.mailbox)
                .and_then(|(_, mailbox)| mailbox.sync.map(|sync| sync.uid_validity));
            let (Some(uid), Some(uid_validity)) = (message.uid, validity) else {
                return Err(refused(
                    "not_synced",
                    &format!(
                        "Message {id} is not on the mail server yet. Try again once the app has synced."
                    ),
                ));
            };
            let (flags_after, moved_to) = match change {
                Change::Flag { mode, flags } => {
                    let mut changed = message.flags.clone();
                    changed.apply(*mode, flags);
                    (changed, None)
                }
                Change::Move(to) => {
                    let (to, to_name) = target(&agents, &places, account, to, tool)?;
                    (message.flags.clone(), (to != message.mailbox).then_some(to_name))
                }
            };
            before.push(state(id, account, name, &message.flags));
            after.push(state(
                id,
                account,
                moved_to.unwrap_or(name.as_str()),
                &flags_after,
            ));
            if matches!(change, Change::Move(_)) && moved_to.is_none() {
                continue;
            }
            let (messages, _) = groups.entry((account.0, message.mailbox.0)).or_insert_with(|| {
                (
                    Messages {
                        mailbox: name.clone(),
                        uid_validity,
                        uids: Vec::new(),
                    },
                    moved_to,
                )
            });
            messages.uids.push(uid);
        }
        let first = groups.keys().next().map(|(account, _)| AccountId(*account));
        let actions = groups
            .into_iter()
            .map(|((account, _), (messages, moved_to))| {
                let action = match (change, moved_to) {
                    (Change::Flag { mode, flags }, _) => Action::Flag {
                        messages,
                        mode: *mode,
                        flags: flags.clone(),
                    },
                    (Change::Move(_), to) => Action::Move {
                        messages,
                        to: to.unwrap_or_default().to_owned(),
                    },
                };
                (AccountId(account), action)
            })
            .collect();
        let logged = AgentChange {
            agent: agent(),
            tool: tool.key().to_owned(),
            actions,
            before: Value::Array(before).to_string(),
            after: Value::Array(after).to_string(),
        };
        let queued = !logged.actions.is_empty();
        let id = store
            .queue_agent_change(&logged, SystemTime::now())
            .map_err(store_failed)?
            .map_err(|limit| over_limit(limit, SystemTime::now()))?;
        touched(Touched {
            account: first,
            ..Touched::default()
        });
        Ok(pretty(&json!({
            "change": id,
            "queued": queued,
            "note": "undo_action with this change takes it back.",
        })))
    }

    fn undo_change(&self, change: u64) -> Reply {
        let mut store = self.store();
        let agents = self.change_access(&store)?;
        let agent = agent();
        let logged = store.agent_change(change, &agent).map_err(store_failed)?;
        if let Some(logged) = logged.filter(|logged| logged.undone_at.is_none())
            && !still_allowed(&agents, &places(&store).map_err(store_failed)?, &logged)
        {
            return Err(refused(
                "tool_off",
                &format!(
                    "Change {change} can't be undone: since then the user switched {} off for its account, \
                     or hid the account or a mailbox of its messages. Nothing was changed.",
                    logged.tool
                ),
            ));
        }
        let undone = store
            .undo_agent_change(change, &agent, SystemTime::now())
            .map_err(store_failed)?;
        match undone {
            Undone::Undone => Ok(pretty(&json!({ "undone": true, "change": change }))),
            Undone::NoSuchChange => Err(refused(
                "no_such_change",
                &format!(
                    "There is no change {change} of yours. undo_action takes the change a tool returned."
                ),
            )),
            Undone::AlreadyUndone => Err(refused(
                "already_undone",
                &format!("Change {change} is undone already."),
            )),
            Undone::Irreversible => Err(refused(
                "cannot_undo",
                &format!(
                    "Change {change} can't be undone: the mail server made it, and a moved message has no \
                     Message-ID to find it by, or its mailbox was rebuilt since. Nothing was changed."
                ),
            )),
        }
    }
}

/// The refusal of a change over `limit`, with when to try again.
fn over_limit(limit: ChangeRefused, now: SystemTime) -> String {
    let (message, retry_at) = match limit {
        ChangeRefused::MinuteLimit { retry_at } => (
            format!("Agents may make {AGENT_CHANGES_PER_MINUTE} changes a minute."),
            retry_at,
        ),
        ChangeRefused::DayLimit { retry_at } => (
            format!("Agents may make {AGENT_CHANGES_PER_DAY} changes a day."),
            retry_at,
        ),
    };
    let wait = retry_at.duration_since(now).unwrap_or_default().as_secs();
    json!({
        "refused": "rate_limited",
        "message": format!("{message} Try again in {wait} seconds."),
        "retry_at": date(Some(retry_at)),
        "retry_after_seconds": wait,
    })
    .to_string()
}

#[tool_router(router = change_router, vis = "pub(super)")]
impl<C: Connect> MailServer<C> {
    #[tool(
        description = "Marks messages read (\\Seen), at most 50 by id. Only where the user switched mark_read on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn mark_read(&self, Parameters(args): Parameters<ChangeArgs>) -> Reply {
        self.change(
            AgentTool::MarkRead,
            &args.ids,
            &flag(StoreMode::Add, flags(true, false, Vec::new())),
        )
    }

    #[tool(
        description = "Marks messages unread, at most 50 by id. Only where the user switched mark_unread on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn mark_unread(&self, Parameters(args): Parameters<ChangeArgs>) -> Reply {
        self.change(
            AgentTool::MarkUnread,
            &args.ids,
            &flag(StoreMode::Remove, flags(true, false, Vec::new())),
        )
    }

    #[tool(
        description = "Flags (stars) messages (\\Flagged), at most 50 by id. Only where the user switched flag on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn flag(&self, Parameters(args): Parameters<ChangeArgs>) -> Reply {
        self.change(
            AgentTool::Flag,
            &args.ids,
            &flag(StoreMode::Add, flags(false, true, Vec::new())),
        )
    }

    #[tool(
        description = "Removes the flag (star) from messages, at most 50 by id. Only where the user switched unflag on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn unflag(&self, Parameters(args): Parameters<ChangeArgs>) -> Reply {
        self.change(
            AgentTool::Unflag,
            &args.ids,
            &flag(StoreMode::Remove, flags(false, true, Vec::new())),
        )
    }

    #[tool(
        description = "Adds a user keyword (a tag) to messages, at most 50 by id. Only where the user switched add_keyword on for the account; system flags and junk keywords are refused. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn add_keyword(&self, Parameters(args): Parameters<KeywordArgs>) -> Reply {
        check_keyword(&args.keyword)?;
        self.change(
            AgentTool::AddKeyword,
            &args.ids,
            &flag(StoreMode::Add, flags(false, false, vec![args.keyword])),
        )
    }

    #[tool(
        description = "Removes a user keyword (a tag) from messages, at most 50 by id. Only where the user switched remove_keyword on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn remove_keyword(&self, Parameters(args): Parameters<KeywordArgs>) -> Reply {
        check_keyword(&args.keyword)?;
        self.change(
            AgentTool::RemoveKeyword,
            &args.ids,
            &flag(StoreMode::Remove, flags(false, false, vec![args.keyword])),
        )
    }

    #[tool(
        name = "move",
        description = "Moves messages, at most 50 by id, to another mailbox of their own account that agents may see: give its name as list_mailboxes shows it, or \"archive\" for the account's Archive mailbox. Never into Junk, Sent or Trash. Only where the user switched move on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn move_messages(&self, Parameters(args): Parameters<MoveArgs>) -> Reply {
        self.change(AgentTool::Move, &args.ids, &Change::Move(Target::Named(args.to)))
    }

    #[tool(
        description = "Moves messages, at most 50 by id, to their account's Trash mailbox. Nothing is ever deleted: a message already in Trash stays there. Only where the user switched trash on for the account. Returns the change, which undo_action takes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn trash(&self, Parameters(args): Parameters<ChangeArgs>) -> Reply {
        self.change(
            AgentTool::Trash,
            &args.ids,
            &Change::Move(Target::Role(MailboxRole::Trash)),
        )
    }

    #[tool(
        description = "Takes back a change you made with mark_read, mark_unread, flag, unflag, add_keyword, remove_keyword, move or trash, by the change it returned, on the mail server too. Only while the user still has that tool on for the account and shows you its mailboxes. Says so when the server's change can't be taken back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn undo_action(&self, Parameters(args): Parameters<UndoArgs>) -> Reply {
        self.undo_change(args.change)
    }
}
