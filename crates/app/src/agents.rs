//! What agents do over MCP, as the app shows it (ADR-0006, SPEC §3.7): the approval card of a
//! send an agent asked for, and the activity log with each call's draft or send.

use std::time::SystemTime;

use engine::{Address, LocalDraft};
use mail_mime::display_address;
use mail_store::{AgentCall, AgentSend, AgentSendState, Store};

/// How many logged calls the activity view lists, newest first.
pub(crate) const ACTIVITY_SHOWN: usize = 100;

/// The headers of the message an agent asks to send, as it would go: every recipient, Bcc too.
pub(crate) fn approval_fields(draft: &LocalDraft) -> Vec<(&'static str, String)> {
    let list = |addresses: &[Address]| {
        addresses
            .iter()
            .map(display_address)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut fields = vec![("From", display_address(&draft.from)), ("To", list(&draft.to))];
    if !draft.cc.is_empty() {
        fields.push(("Cc", list(&draft.cc)));
    }
    if !draft.bcc.is_empty() {
        fields.push(("Bcc", list(&draft.bcc)));
    }
    fields.push(("Subject", crate::labels::subject(Some(&draft.subject))));
    fields
}

/// The whole text that would go: the agent's words, and the quote or forward below them.
pub(crate) fn approval_body(draft: &LocalDraft) -> String {
    format!("{}{}", draft.text, draft.quoted)
}

/// Who asks, for the card's title.
pub(crate) fn asker(send: &AgentSend) -> String {
    match send.client.trim() {
        "" => "An agent".to_owned(),
        client => client.to_owned(),
    }
}

/// One line of the activity view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Activity {
    pub at: SystemTime,
    pub client: String,
    pub tool: String,
    /// The call's arguments, and why it failed when it did.
    pub summary: String,
    /// The draft or send the call wrote, and what became of it.
    pub linked: Option<String>,
    /// The draft the call wrote while the user can still open it: kept, and neither sent nor
    /// waiting for approval. Open even before it reaches the server's Drafts mailbox.
    pub draft: Option<u64>,
}

/// The newest [`ACTIVITY_SHOWN`] calls agents made, each with the draft or send it wrote.
pub(crate) fn activity(store: &Store) -> Vec<Activity> {
    store
        .agent_log(ACTIVITY_SHOWN)
        .unwrap_or_default()
        .into_iter()
        .map(|call| Activity {
            linked: linked(store, &call),
            draft: openable(store, &call),
            at: call.at,
            client: call.client.unwrap_or_else(|| "agent".to_owned()),
            summary: match call.outcome.as_str() {
                "ok" => call.arguments,
                outcome => format!("{} \u{b7} {outcome}", call.arguments),
            },
            tool: call.tool,
        })
        .collect()
}

fn openable(store: &Store, call: &AgentCall) -> Option<u64> {
    let draft = call.draft.filter(|_| call.send.is_none())?;
    matches!(store.draft_state(draft), Ok(Some((false, _)))).then_some(draft)
}

fn linked(store: &Store, call: &AgentCall) -> Option<String> {
    if let Some(send) = call.send {
        let state = store.agent_send(send).ok().flatten().map(|send| send.state);
        let subject = call
            .draft
            .and_then(|draft| store.draft(draft).ok().flatten())
            .map_or_default(|draft| {
                format!(
                    " \u{201c}{}\u{201d}",
                    crate::labels::subject(Some(&draft.subject))
                )
            });
        return Some(match state {
            Some(AgentSendState::Pending) => format!("Send{subject} waits for your approval"),
            Some(AgentSendState::Approved) => format!("Send{subject} approved"),
            Some(AgentSendState::Rejected) | None => "Send rejected".to_owned(),
        });
    }
    let draft = call.draft?;
    let place = match call.uid {
        Some(uid) => format!("in Drafts, UID {}", uid.get()),
        None => "waiting to be saved in Drafts".to_owned(),
    };
    let message_id = call
        .message_id
        .as_deref()
        .map_or_default(|id| format!(" \u{b7} <{id}>"));
    Some(match store.draft(draft).ok().flatten() {
        Some(kept) => format!(
            "Draft \u{201c}{}\u{201d} {place}{message_id}",
            crate::labels::subject(Some(&kept.subject))
        ),
        None => format!("Draft sent or discarded{message_id}"),
    })
}

/// A send an agent asks for, as the driver's `agent-send` command makes one: to grace@ from the
/// first account, waiting for approval.
#[cfg(any(test, feature = "driver"))]
pub(crate) fn ask_for_demo_send(store: &mut Store) -> Result<u64, String> {
    let account = store
        .accounts()
        .map_err(|error| error.to_string())?
        .into_iter()
        .next()
        .ok_or("there is no account")?;
    let mut draft = LocalDraft {
        to: vec![Address {
            name: None,
            email: "grace@example.org".into(),
        }],
        cc: vec![Address {
            name: None,
            email: "ada@example.org".into(),
        }],
        subject: "Notes from Tuesday".into(),
        text: "Hi Grace,\n\nHere are the notes from Tuesday's review. The release moves to the \
               14th, and the migration guide needs one more pass.\n\nThanks,\n"
            .into(),
        plain: true,
        ..LocalDraft::new(0, account.id, account.identities.default_identity().address())
    };
    let client = "claude-code";
    let asked = store
        .ask_to_send(&mut draft, client, SystemTime::now())
        .map_err(|error| error.to_string())?
        .map_err(|refused| format!("{refused:?}"))?;
    store
        .log_agent_call(&AgentCall {
            at: SystemTime::now(),
            client: Some(client.into()),
            tool: "search".into(),
            arguments: r#"{"query":"from:grace review"}"#.into(),
            outcome: "ok".into(),
            account: None,
            draft: None,
            message_id: None,
            send: None,
            uid: None,
        })
        .map_err(|error| error.to_string())?;
    store
        .log_agent_call(&AgentCall {
            at: SystemTime::now(),
            client: Some(client.into()),
            tool: "send_email".into(),
            arguments:
                r#"{"to":["grace@example.org"],"cc":["ada@example.org"],"subject":"Notes from Tuesday"}"#
                    .into(),
            outcome: "ok".into(),
            account: Some(account.id),
            draft: Some(draft.id),
            message_id: None,
            send: Some(asked),
            uid: None,
        })
        .map_err(|error| error.to_string())?;
    Ok(asked)
}

#[cfg(test)]
mod tests {
    use engine::AccountId;

    use super::*;

    fn store() -> (tempfile::TempDir, Store, AccountId) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        let account = crate::demo::seed(&mut store, 0).unwrap();
        (directory, store, account)
    }

    fn address(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    #[test]
    fn the_approval_card_shows_the_whole_message() {
        let draft = LocalDraft {
            to: vec![address("grace@example.org")],
            cc: vec![address("ada@example.org")],
            bcc: vec![address("bea@example.org")],
            subject: "Notes".into(),
            text: "Here they are.".into(),
            quoted: "\n\nGrace wrote:\n> Notes?".into(),
            ..LocalDraft::new(1, AccountId(1), address("demo1@example.org"))
        };
        assert_eq!(
            (approval_fields(&draft), approval_body(&draft)),
            (
                vec![
                    ("From", "demo1@example.org".to_owned()),
                    ("To", "grace@example.org".to_owned()),
                    ("Cc", "ada@example.org".to_owned()),
                    ("Bcc", "bea@example.org".to_owned()),
                    ("Subject", "Notes".to_owned()),
                ],
                "Here they are.\n\nGrace wrote:\n> Notes?".to_owned()
            )
        );
    }

    #[test]
    fn the_activity_view_lists_every_call_with_its_draft_or_send() {
        let (_directory, mut store, account) = store();
        ask_for_demo_send(&mut store).unwrap();
        let mut draft = LocalDraft {
            subject: "Lunch?".into(),
            ..LocalDraft::new(0, account, address("demo1@example.org"))
        };
        store
            .put_agent_draft(&mut draft, "claude-code", "m1@example.org")
            .unwrap();
        let call = |tool: &str, outcome: &str| AgentCall {
            at: SystemTime::now(),
            client: Some("claude-code".into()),
            tool: tool.into(),
            arguments: "{}".into(),
            outcome: outcome.into(),
            account: Some(account),
            draft: None,
            message_id: None,
            send: None,
            uid: None,
        };
        let logged = [
            AgentCall {
                draft: Some(draft.id),
                message_id: Some("m1@example.org".into()),
                ..call("create_draft", "ok")
            },
            call("read_message", "There is no message 9."),
        ];
        for entry in &logged {
            store.log_agent_call(entry).unwrap();
        }
        let shown: Vec<(String, String, Option<String>)> = activity(&store)
            .into_iter()
            .map(|line| (line.tool, line.summary, line.linked))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "read_message".into(),
                    "{} \u{b7} There is no message 9.".into(),
                    None
                ),
                (
                    "create_draft".into(),
                    "{}".into(),
                    Some(
                        "Draft \u{201c}Lunch?\u{201d} waiting to be saved in Drafts \u{b7} <m1@example.org>"
                            .into()
                    )
                ),
                (
                    "send_email".into(),
                    r#"{"to":["grace@example.org"],"cc":["ada@example.org"],"subject":"Notes from Tuesday"}"#
                        .into(),
                    Some("Send \u{201c}Notes from Tuesday\u{201d} waits for your approval".into())
                ),
                ("search".into(), r#"{"query":"from:grace review"}"#.into(), None),
            ]
        );
    }

    #[test]
    fn an_agent_draft_opens_from_the_activity_view_before_it_reaches_the_server() {
        let (_directory, mut store, account) = store();
        ask_for_demo_send(&mut store).unwrap();
        let mut draft = LocalDraft {
            subject: "Lunch?".into(),
            ..LocalDraft::new(0, account, address("demo1@example.org"))
        };
        store
            .put_agent_draft(&mut draft, "claude-code", "m1@example.org")
            .unwrap();
        let save = engine::Action::AppendDraft {
            draft: draft.id,
            message: b"Subject: Lunch?\r\n\r\n".to_vec(),
            replaces: Vec::new(),
        };
        store.queue(account, &save).unwrap();
        store
            .log_agent_call(&AgentCall {
                at: SystemTime::now(),
                client: Some("claude-code".into()),
                tool: "create_draft".into(),
                arguments: "{}".into(),
                outcome: "ok".into(),
                account: Some(account),
                draft: Some(draft.id),
                message_id: Some("m1@example.org".into()),
                send: None,
                uid: None,
            })
            .unwrap();
        let openable = |store: &Store| -> Vec<Option<u64>> {
            activity(store).into_iter().map(|line| line.draft).collect()
        };
        let before = openable(&store);
        let opened = store.draft(draft.id).unwrap().map(|kept| kept.subject);
        store.hand_over(draft.id, None).unwrap();
        assert_eq!(
            (before, opened, openable(&store)),
            (
                vec![Some(draft.id), None, None],
                Some("Lunch?".to_owned()),
                vec![None, None, None]
            )
        );
    }

    #[test]
    fn the_driver_can_ask_for_an_agent_send() {
        let (_directory, mut store, _) = store();
        let send = ask_for_demo_send(&mut store).unwrap();
        let (pending, draft) = store.pending_agent_send().unwrap().unwrap();
        assert_eq!(
            (pending.id, asker(&pending), draft.subject.as_str()),
            (send, "claude-code".to_owned(), "Notes from Tuesday")
        );
    }
}
