//! What a token lets an agent do (docs/SECURITY-SERVER.md, AGENT-3).

use engine::AgentTool;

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

/// Whether `scopes` open `tool`. `send_email` has no scope, so none does.
pub(crate) fn opens(scopes: &[String], tool: &str) -> bool {
    let scope = SCOPES
        .iter()
        .find(|(_, tools)| tools.contains(&tool))
        .map_or(tool, |(scope, _)| scope);
    check_scope(scope).is_ok() && scopes.iter().any(|given| given == scope)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_opens_with_its_own_scope_and_sending_with_none() {
        let opened = |scopes: &str, tool| {
            let scopes: Vec<String> = scopes.split(' ').map(str::to_owned).collect();
            opens(&scopes, tool)
        };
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
