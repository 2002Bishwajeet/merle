//! The commands of the inbox, the reader and the compose pane in one table: what each runs, its
//! keys and where they work, and what the palette calls it. The component-local keys, such as
//! the arrows of a tab strip, stay with their component, and the menu bar's with [`crate::menu`].

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{SelectDown, SelectUp};
use gpui_kit::component::menu::ShowContextMenu;
use gpui_kit::{Action, App, KeyBinding, SharedString};

use crate::compose::{BODY_CONTEXT, KEY_CONTEXT as COMPOSE};
use crate::desktop::pause_label;
use crate::inbox::LIST_KEY_CONTEXT as LIST;
use crate::markup::Format;
use crate::reader::KEY_CONTEXT as READER;
use crate::{compose, inbox, keys, reader};

/// The main window's key context, around every other one here.
pub(crate) const WINDOW_KEY_CONTEXT: &str = "Inbox";
/// Single-letter keys must not fire while a text input, the compose pane or Settings has focus:
/// gpui-kit's inputs set the "Input" key context.
const TYPING_FREE: &str = "Inbox && !Input && !Compose && !Settings && !AccountPage && !TabEditor";

/// Each format of a message's text: its key, toolbar button, label and icon.
pub(crate) const FORMATS: [(Format, &str, &str, &str, IconName); 5] = [
    (Format::Bold, keys::BOLD, "compose-bold", "Bold", IconName::Bold),
    (
        Format::Italic,
        keys::ITALIC,
        "compose-italic",
        "Italic",
        IconName::Italic,
    ),
    (Format::Link, keys::LINK, "compose-link", "Link", IconName::Link),
    (
        Format::Bullets,
        keys::BULLETS,
        "compose-bullets",
        "Bulleted list",
        IconName::List,
    ),
    (
        Format::Numbers,
        keys::NUMBERS,
        "compose-numbers",
        "Numbered list",
        IconName::ListOrdered,
    ),
];

/// When the palette lists a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    Always,
    /// Nothing covers the list and the message shown, so they can be acted on.
    Mail,
    /// The list shows a folder that can be renamed or deleted.
    OwnFolder,
    /// The list shows a Trash.
    Trash,
    /// The message shown is an invitation that can be answered.
    Invitation,
    /// The message shown has a meeting that still stands.
    Meeting,
    /// New mail notifies, or do not disturb is on.
    Notifying(bool),
    /// The notifications are paused, or not.
    Paused(bool),
    SettingsClosed,
}

pub(crate) struct Command {
    pub(crate) action: Box<dyn Action>,
    /// The palette's names for it. The first whose time it is counts, and with none of them the
    /// palette leaves the command out.
    pub(crate) names: Vec<(When, SharedString)>,
    keys: Vec<KeyBinding>,
}

impl Command {
    fn named(mut self, when: When, name: impl Into<SharedString>) -> Self {
        self.names.push((when, name.into()));
        self
    }
}

/// `action` on `keys`, each a chord and the key context it works in.
fn command(action: impl Action + Clone, keys: &[(&'static str, &str)]) -> Command {
    Command {
        keys: keys
            .iter()
            .map(|&(chord, context)| KeyBinding::new(chord, action.clone(), Some(context)))
            .collect(),
        action: Box::new(action),
        names: Vec::new(),
    }
}

/// Every command, those of the palette in its order.
pub(crate) fn commands() -> Vec<Command> {
    use When::{Always, Invitation, Mail, Meeting, Notifying, OwnFolder, Paused, SettingsClosed, Trash};

    let mut commands = vec![
        command(inbox::Archive, &[("e", TYPING_FREE)]).named(Mail, "Archive"),
        command(inbox::Delete, &[("#", TYPING_FREE)]).named(Mail, "Delete"),
        command(inbox::Junk, &[("!", TYPING_FREE)]).named(Mail, "Mark as junk"),
        command(inbox::NotJunk, &[("shift-j", TYPING_FREE)]).named(Mail, "Mark as not junk"),
        command(inbox::MoveTo, &[("v", TYPING_FREE)]).named(Mail, "Move to a mailbox"),
        command(inbox::ToggleCheck, &[("x", TYPING_FREE)]).named(Mail, "Select or unselect"),
        command(inbox::SelectAll, &[(keys::SELECT_ALL, LIST)]).named(Mail, "Select all"),
        command(inbox::MarkAllRead, &[]).named(Mail, "Mark all as read"),
        command(inbox::NewFolder, &[]).named(Mail, "New folder"),
        command(inbox::ToggleFlag, &[("s", TYPING_FREE)]).named(Mail, "Flag or unflag"),
        command(inbox::ToggleRead, &[("u", TYPING_FREE)]).named(Mail, "Mark as read or unread"),
        command(inbox::Snooze, &[("b", TYPING_FREE)]).named(Mail, "Snooze"),
        command(inbox::Unsnooze, &[("shift-b", TYPING_FREE)]).named(Mail, "Unsnooze"),
        command(inbox::ShowSnoozed, &[]).named(Mail, "Go to Snoozed"),
        command(inbox::ShowScheduled, &[]).named(Mail, "Go to Scheduled"),
        command(
            inbox::SearchOnServer,
            &[(keys::SERVER_SEARCH, WINDOW_KEY_CONTEXT)],
        )
        .named(Mail, "Search on server"),
        command(inbox::NewMessage, &[("c", TYPING_FREE)]).named(Mail, "New message"),
        command(inbox::Reply, &[("r", TYPING_FREE)]).named(Mail, "Reply"),
        command(inbox::ReplyAll, &[("a", TYPING_FREE)]).named(Mail, "Reply all"),
        command(inbox::Forward, &[("f", TYPING_FREE)]).named(Mail, "Forward"),
        command(inbox::EditDraft, &[("shift-e", TYPING_FREE)]).named(Mail, "Edit draft"),
        command(inbox::PrintMessage, &[(keys::PRINT, TYPING_FREE)]).named(Mail, "Print…"),
        command(inbox::PrintConversation, &[]).named(Mail, "Print conversation…"),
        command(inbox::SavePdf, &[]).named(Mail, "Save as PDF…"),
        command(reader::NextInThread, &[("n", TYPING_FREE)]).named(Mail, "Next message in the thread"),
        command(reader::PreviousInThread, &[("p", TYPING_FREE)])
            .named(Mail, "Previous message in the thread"),
        command(reader::ToggleSimplified, &[("shift-v", TYPING_FREE)]).named(Mail, "Simplified view"),
        command(reader::ToggleRemoteContent, &[("i", TYPING_FREE)])
            .named(Mail, "Load or block remote content"),
        command(reader::AlwaysLoadRemoteContent, &[])
            .named(Mail, "Always load remote content from this sender"),
        command(reader::LoadAllRemoteContent, &[("shift-l", TYPING_FREE)])
            .named(Mail, "Load all remote content in this message"),
        command(reader::ToggleQuoted, &[("q", TYPING_FREE)]).named(Mail, "Show or hide quoted text"),
        command(reader::FindInMessage, &[(keys::FIND, TYPING_FREE)]).named(Mail, "Find in message"),
        command(reader::Unsubscribe, &[]).named(Mail, "Unsubscribe"),
        command(inbox::UndoLast, &[(keys::UNDO, TYPING_FREE)]).named(Mail, "Undo"),
        command(inbox::RenameFolder, &[]).named(OwnFolder, "Rename this folder"),
        command(inbox::DeleteFolder, &[]).named(OwnFolder, "Delete this folder"),
        command(inbox::EmptyTrash, &[]).named(Trash, "Empty Trash"),
        command(reader::AcceptInvitation, &[]).named(Invitation, "Accept the invitation"),
        command(reader::MaybeInvitation, &[]).named(Invitation, "Answer the invitation with maybe"),
        command(reader::DeclineInvitation, &[]).named(Invitation, "Decline the invitation"),
        command(reader::OpenInCalendar, &[]).named(Meeting, "Open in calendar"),
        command(inbox::FocusSearch, &[("/", TYPING_FREE)]).named(Always, "Search"),
        command(inbox::CheckForMail, &[(keys::CHECK_MAIL, WINDOW_KEY_CONTEXT)])
            .named(Always, "Check for new mail"),
        command(inbox::ToggleDoNotDisturb, &[("shift-d", TYPING_FREE)])
            .named(Notifying(true), "Turn on do not disturb")
            .named(Notifying(false), "Turn off do not disturb"),
        command(inbox::ResumeNotifications, &[]).named(Paused(true), pause_label(true)),
        command(inbox::PauseUntilTomorrow, &[]).named(Paused(false), pause_label(false)),
        command(inbox::AddAccount, &[]).named(Always, "Add an account"),
        command(inbox::ImportMail, &[]).named(Always, "Import mail from another app"),
        command(inbox::OpenSettings, &[(keys::SETTINGS, WINDOW_KEY_CONTEXT)])
            .named(SettingsClosed, "Settings"),
        command(inbox::OpenPalette, &[(keys::PALETTE, WINDOW_KEY_CONTEXT)]),
        command(inbox::FocusMessageList, &[("escape", WINDOW_KEY_CONTEXT)]),
        command(inbox::FocusNextPane, &[("f6", WINDOW_KEY_CONTEXT)]),
        command(inbox::ApproveAgentSend, &[(keys::APPROVE, TYPING_FREE)]),
        command(inbox::RejectAgentSend, &[(keys::REJECT, TYPING_FREE)]),
        command(SelectDown, &[("j", LIST)]),
        command(SelectUp, &[("k", LIST)]),
        command(reader::RetryRemoteContent, &[("shift-i", TYPING_FREE)]),
        command(reader::CopySelection, &[(keys::COPY, READER)]),
        command(reader::LineUp, &[("up", READER)]),
        command(reader::LineDown, &[("down", READER)]),
        command(reader::PageUp, &[("pageup", READER), ("shift-space", READER)]),
        command(reader::PageDown, &[("pagedown", READER), ("space", READER)]),
        command(reader::ScrollTop, &[("home", READER)]),
        command(reader::ScrollBottom, &[("end", READER)]),
        command(reader::NextMessage, &[("j", READER)]),
        command(reader::PreviousMessage, &[("k", READER)]),
        command(reader::NewestMessage, &[("enter", READER)]),
        command(compose::Send, &[(keys::SEND, COMPOSE)]),
        command(compose::SendLater, &[(keys::SEND_LATER, COMPOSE)]),
        command(compose::Close, &[("escape", COMPOSE)]),
        command(compose::NextDraft, &[(keys::NEXT_DRAFT, COMPOSE)]),
        command(compose::PreviousDraft, &[(keys::PREVIOUS_DRAFT, COMPOSE)]),
        command(compose::AttachFiles, &[(keys::ATTACH, COMPOSE)]),
        command(compose::Discard, &[(keys::DISCARD, COMPOSE)]),
        command(compose::EditRecipients, &[(keys::EDIT_RECIPIENTS, COMPOSE)]),
        command(compose::ChooseFrom, &[(keys::CHOOSE_FROM, COMPOSE)]),
        command(compose::ToggleEncrypt, &[(keys::ENCRYPT, COMPOSE)]),
        command(compose::ToggleSign, &[(keys::SIGN, COMPOSE)]),
        command(compose::TogglePlainText, &[(keys::PLAIN_TEXT, COMPOSE)]),
        command(ShowContextMenu, &[("menu", COMPOSE)]),
    ];
    commands.extend(FORMATS.map(|(format, key, ..)| {
        let keys = &[(key, BODY_CONTEXT)];
        match format {
            Format::Bold => command(compose::Bold, keys),
            Format::Italic => command(compose::Italic, keys),
            Format::Link => command(compose::InsertLink, keys),
            Format::Bullets => command(compose::BulletedList, keys),
            Format::Numbers => command(compose::NumberedList, keys),
        }
    }));
    commands
}

/// Binds the keys of every command.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys(commands().into_iter().flat_map(|command| command.keys));
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui_kit::KeyContext;

    use super::*;

    #[test]
    fn every_command_of_the_palette_has_a_key_or_is_deliberately_keyless() {
        let keyless: [&dyn Action; 19] = [
            &inbox::MarkAllRead,
            &inbox::NewFolder,
            &inbox::ShowSnoozed,
            &inbox::ShowScheduled,
            &inbox::PrintConversation,
            &inbox::SavePdf,
            &reader::AlwaysLoadRemoteContent,
            &reader::Unsubscribe,
            &inbox::RenameFolder,
            &inbox::DeleteFolder,
            &inbox::EmptyTrash,
            &reader::AcceptInvitation,
            &reader::MaybeInvitation,
            &reader::DeclineInvitation,
            &reader::OpenInCalendar,
            &inbox::ResumeNotifications,
            &inbox::PauseUntilTomorrow,
            &inbox::AddAccount,
            &inbox::ImportMail,
        ];
        let without_a_key: Vec<&str> = commands()
            .iter()
            .filter(|command| !command.names.is_empty() && command.keys.is_empty())
            .map(|command| command.action.name())
            .collect();
        assert_eq!(without_a_key, keyless.map(Action::name));
    }

    #[test]
    fn no_key_is_bound_twice_in_one_context() {
        let contexts = [WINDOW_KEY_CONTEXT, LIST, READER, COMPOSE, BODY_CONTEXT]
            .map(|context| KeyContext::parse(context).unwrap());
        let mut bound = HashSet::new();
        for binding in commands().iter().flat_map(|command| &command.keys) {
            let predicate = binding.predicate().unwrap();
            let chord: Vec<_> = binding
                .keystrokes()
                .iter()
                .map(|key| key.inner().clone())
                .collect();
            let action = binding.action().name();
            let context = contexts
                .iter()
                .position(|context| predicate.eval(std::slice::from_ref(context)));
            assert!(
                context.is_some(),
                "{action} is in a context this test doesn't know"
            );
            assert!(
                bound.insert((context, chord)),
                "{action} takes the key of another"
            );
        }
    }
}
