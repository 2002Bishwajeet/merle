//! What a token lets an agent do (docs/SECURITY-SERVER.md, AGENT-3).

use engine::AgentTool;
use mail_store::AgentGrant;

/// The scopes and the tools each of them opens. A tool that changes mail has no scope yet that an ADR names, so
/// it is named itself, by the token.
const SCOPES: [(&str, &[&str]); 2] = [
    (
        "read",
        &[
            "list_mailboxes",
            "search",
            "read_message",
            "read_attachment",
            "read_thread",
        ],
    ),
    ("draft", &["create_draft", "revise_draft", "discard_draft"]),
];
const UNDO: &str = "undo_action";

/// What a token gets when nothing is named for it.
pub const DEFAULT_SCOPE: &str = "read";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScopeError {
    #[error("agents can't send from a server: it has no page yet where you would approve the mail")]
    Send,
    #[error("there is no scope {0:?}: use {known}", known = known().join(", "))]
    Unknown(String),
}

/// Checks that a token can be given `scope`.
pub fn check_scope(scope: &str) -> Result<(), ScopeError> {
    match scope {
        "send" | "send_email" => Err(ScopeError::Send),
        _ if known().contains(&scope) => Ok(()),
        _ => Err(ScopeError::Unknown(scope.to_owned())),
    }
}

fn known() -> Vec<&'static str> {
    SCOPES
        .iter()
        .map(|(scope, _)| *scope)
        .chain(AgentTool::ALL.iter().map(|tool| tool.key()))
        .chain([UNDO])
        .collect()
}

/// The scopes an agent elsewhere can be given.
pub(crate) fn offered() -> [&'static str; SCOPES.len()] {
    SCOPES.map(|(scope, _)| scope)
}

/// The scope that opens `tool`, which one that sends or changes mail doesn't have.
pub(crate) fn scope_of(tool: &str) -> Option<&'static str> {
    let with_it = SCOPES.iter().find(|(_, tools)| tools.contains(&tool));
    with_it.map(|(scope, _)| *scope)
}

/// Whether `grant` opens `tool`. A tool that changes mail opens by its own name, and only for an agent on this
/// machine. `send_email` opens for none.
pub(crate) fn opens(grant: &AgentGrant, tool: &str) -> bool {
    let has = |scope: &str| grant.scopes.iter().any(|given| given == scope);
    match scope_of(tool) {
        Some(scope) => has(scope),
        None => grant.client.is_none() && check_scope(tool).is_ok() && has(tool),
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;

    fn grant(scopes: &str, client: Option<&str>) -> AgentGrant {
        AgentGrant {
            id: 1,
            label: "notes".into(),
            scopes: scopes.split(' ').map(str::to_owned).collect(),
            accounts: None,
            client: client.map(str::to_owned),
            expires_at: None,
            created_at: UNIX_EPOCH,
            last_used_at: None,
        }
    }

    #[test]
    fn a_remote_grant_never_opens_a_tool_that_sends_or_changes_mail() {
        let everything = [&offered()[..], &known(), &["send", "send_email"]]
            .concat()
            .join(" ");
        let (remote, local) = (
            grant(&everything, Some("https://a.example/c")),
            grant(&everything, None),
        );
        assert!(opens(&remote, "search") && opens(&remote, "create_draft"));
        for tool in AgentTool::ALL.iter().map(|tool| tool.key()).chain([UNDO]) {
            assert!(opens(&local, tool) && !opens(&remote, tool), "{tool}");
        }
        assert!(!opens(&remote, "send_email"));
        assert_eq!(offered(), ["read", "draft"]);
    }

    #[test]
    fn a_tool_opens_with_its_own_scope_and_sending_with_none() {
        let opened = |scopes: &str, tool| opens(&grant(scopes, None), tool);
        assert!(opened("read", "search") && !opened("read", "create_draft"));
        assert!(opened("draft", "create_draft") && !opened("draft", "search"));
        assert!(opened("read move", "move") && !opened("read move", "trash"));
        assert!(!opened("move", "undo_action") && opened("move undo_action", "undo_action"));
        assert!(
            !opened("search", "search"),
            "a scope is no tool's name but a change's"
        );
        assert!(!opened("send send_email read draft", "send_email"));
        assert!(!opened("new_tool", "new_tool"));
    }

    #[test]
    fn a_token_can_not_get_an_unknown_scope() {
        for scope in ["", "write", "search", "Read", "read,draft"] {
            assert_eq!(check_scope(scope), Err(ScopeError::Unknown(scope.into())));
        }
        assert_eq!(check_scope("send"), Err(ScopeError::Send));
        assert!(known().into_iter().all(|scope| check_scope(scope).is_ok()));
    }
}
