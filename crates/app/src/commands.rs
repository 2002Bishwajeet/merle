//! The commands of the inbox, the reader and the compose pane in one table: what each runs, its
//! keys and where they work, and what the palette calls it. The component-local keys, such as
//! the arrows of a tab strip, stay with their component, and the menu bar's with [`crate::menu`].

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{SelectDown, SelectUp};
use gpui_kit::component::menu::ShowContextMenu;
use gpui_kit::{Action, App, KeyBinding, SharedString};

use crate::compose::{BODY_CONTEXT, Format, KEY_CONTEXT as COMPOSE};
use crate::desktop::pause_label;
use crate::inbox::LIST_KEY_CONTEXT as LIST;
use crate::reader::KEY_CONTEXT as READER;
use crate::{compose, inbox, keys, reader};

/// The main window's key context, around every other one here.
pub(crate) const WINDOW_KEY_CONTEXT: &str = "Inbox";
/// Single-letter keys must not fire while a text input, the compose pane or Settings has focus:
/// gpui-kit's inputs set the "Input" key context.
const TYPING_FREE: &str = "Inbox && !Input && !Compose && !Settings && !AccountPage && !TabEditor";
/// Anywhere in the main window but a text field, for the keyboard sheet's `?`.
const OUTSIDE_TEXT_CONTEXT: &str = "Inbox && !Input";

/// Each format of a message's text: its key, toolbar button and icon.
pub(crate) const FORMATS: [(Format, &str, &str, IconName); 5] = [
    (Format::Bold, keys::BOLD, "compose-bold", IconName::Bold),
    (Format::Italic, keys::ITALIC, "compose-italic", IconName::Italic),
    (Format::Link, keys::LINK, "compose-link", IconName::Link),
    (Format::Bullets, keys::BULLETS, "compose-bullets", IconName::List),
    (
        Format::Numbers,
        keys::NUMBERS,
        "compose-numbers",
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
    /// The panel of a new message stands in a corner, and there is another.
    ComposeMoves,
}

/// The headings of the keyboard sheet, in the order it shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    MoveAround,
    Anywhere,
    WithMessage,
    Write,
}

/// Where the keyboard sheet lists a command. Commands with the same place share its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) group: Group,
    /// The row's position under its heading.
    pub(crate) place: u8,
    /// The key of the row's text.
    pub(crate) label: &'static str,
}

/// Keys a component handles itself, which the sheet names too: the list opens its row on Enter.
pub(crate) const COMPONENT_KEYS: [(Listed, &str); 1] = [(
    Listed {
        group: Group::MoveAround,
        place: 1,
        label: "keyboard.open",
    },
    "enter",
)];

pub(crate) struct Command {
    pub(crate) action: Box<dyn Action>,
    /// The palette's names for it. The first whose time it is counts, and with none of them the
    /// palette leaves the command out.
    pub(crate) names: Vec<(When, SharedString)>,
    pub(crate) keys: Vec<KeyBinding>,
    /// Its row in the keyboard sheet, if it has one.
    pub(crate) listed: Option<Listed>,
}

impl Command {
    fn named(mut self, when: When, name: SharedString) -> Self {
        self.names.push((when, name));
        self
    }

    fn listed(mut self, group: Group, place: u8, label: &'static str) -> Self {
        self.listed = Some(Listed { group, place, label });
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
        listed: None,
    }
}

/// Every command, those of the palette in its order.
pub(crate) fn commands() -> Vec<Command> {
    use Group::{Anywhere, MoveAround, WithMessage, Write};
    use When::{
        Always, ComposeMoves, Invitation, Mail, Meeting, Notifying, OwnFolder, Paused, SettingsClosed, Trash,
    };

    let mut commands = vec![
        command(inbox::Archive, &[("e", TYPING_FREE)])
            .named(Mail, text!("action.archive"))
            .listed(WithMessage, 0, "keyboard.archive"),
        command(inbox::Delete, &[("#", TYPING_FREE)])
            .named(Mail, text!("action.delete"))
            .listed(WithMessage, 1, "keyboard.delete"),
        command(inbox::Junk, &[("!", TYPING_FREE)])
            .named(Mail, text!("palette.junk"))
            .listed(WithMessage, 2, "keyboard.junk"),
        command(inbox::NotJunk, &[("shift-j", TYPING_FREE)]).named(Mail, text!("action.mark_not_junk")),
        command(inbox::MoveTo, &[("v", TYPING_FREE)])
            .named(Mail, text!("palette.move"))
            .listed(WithMessage, 4, "keyboard.move"),
        command(inbox::ToggleCheck, &[("x", TYPING_FREE)]).named(Mail, text!("palette.select")),
        command(inbox::SelectAll, &[(keys::SELECT_ALL, LIST)]).named(Mail, text!("action.select_all")),
        command(inbox::MarkAllRead, &[]).named(Mail, text!("action.mark_all_read")),
        command(inbox::NewFolder, &[]).named(Mail, text!("folder.new")),
        command(inbox::ToggleFlag, &[("s", TYPING_FREE)])
            .named(Mail, text!("palette.flag"))
            .listed(WithMessage, 5, "keyboard.star"),
        command(inbox::ToggleRead, &[("u", TYPING_FREE)])
            .named(Mail, text!("palette.read"))
            .listed(WithMessage, 6, "keyboard.read"),
        command(inbox::Snooze, &[("b", TYPING_FREE)])
            .named(Mail, text!("action.snooze"))
            .listed(WithMessage, 3, "keyboard.snooze"),
        command(inbox::Unsnooze, &[("shift-b", TYPING_FREE)]).named(Mail, text!("action.unsnooze")),
        command(inbox::ShowSnoozed, &[]).named(Mail, text!("palette.snoozed")),
        command(inbox::ShowScheduled, &[]).named(Mail, text!("palette.scheduled")),
        command(
            inbox::SearchOnServer,
            &[(keys::SERVER_SEARCH, WINDOW_KEY_CONTEXT)],
        )
        .named(Mail, text!("search.on_server")),
        command(inbox::NewMessage, &[("c", TYPING_FREE)])
            .named(Mail, text!("palette.new_message"))
            .listed(Write, 0, "keyboard.new_message"),
        command(inbox::MoveCompose, &[]).named(ComposeMoves, text!("palette.move_compose")),
        command(inbox::Reply, &[("r", TYPING_FREE)])
            .named(Mail, text!("action.reply"))
            .listed(Write, 1, "keyboard.reply"),
        command(inbox::ReplyAll, &[("a", TYPING_FREE)])
            .named(Mail, text!("action.reply_all"))
            .listed(Write, 2, "keyboard.reply_all"),
        command(inbox::Forward, &[("f", TYPING_FREE)])
            .named(Mail, text!("action.forward"))
            .listed(Write, 3, "keyboard.forward"),
        command(inbox::EditDraft, &[("shift-e", TYPING_FREE)]).named(Mail, text!("action.edit_draft")),
        command(inbox::PrintMessage, &[(keys::PRINT, TYPING_FREE)]).named(Mail, text!("menu.print")),
        command(inbox::PrintConversation, &[]).named(Mail, text!("message.print_conversation")),
        command(inbox::SavePdf, &[]).named(Mail, text!("menu.save_pdf")),
        command(reader::NextInThread, &[("n", TYPING_FREE)]).named(Mail, text!("palette.next_in_thread")),
        command(reader::PreviousInThread, &[("p", TYPING_FREE)])
            .named(Mail, text!("palette.previous_in_thread")),
        command(reader::ToggleSimplified, &[("shift-v", TYPING_FREE)])
            .named(Mail, text!("palette.simplified")),
        command(reader::ToggleRemoteContent, &[("i", TYPING_FREE)]).named(Mail, text!("palette.remote")),
        command(reader::AlwaysLoadRemoteContent, &[]).named(Mail, text!("palette.always_remote")),
        command(reader::LoadAllRemoteContent, &[("shift-l", TYPING_FREE)])
            .named(Mail, text!("palette.all_remote")),
        command(reader::ToggleQuoted, &[("q", TYPING_FREE)]).named(Mail, text!("palette.quoted")),
        command(reader::FindInMessage, &[(keys::FIND, TYPING_FREE)])
            .named(Mail, text!("reader.find"))
            .listed(MoveAround, 4, "keyboard.find"),
        command(reader::Unsubscribe, &[]).named(Mail, text!("action.unsubscribe")),
        command(inbox::UndoLast, &[(keys::UNDO, TYPING_FREE)])
            .named(Mail, text!("action.undo"))
            .listed(WithMessage, 7, "keyboard.undo"),
        command(inbox::RenameFolder, &[]).named(OwnFolder, text!("palette.rename_folder")),
        command(inbox::DeleteFolder, &[]).named(OwnFolder, text!("palette.delete_folder")),
        command(inbox::EmptyTrash, &[]).named(Trash, text!("action.empty_trash")),
        command(reader::AcceptInvitation, &[]).named(Invitation, text!("palette.accept_invitation")),
        command(reader::MaybeInvitation, &[]).named(Invitation, text!("palette.maybe_invitation")),
        command(reader::DeclineInvitation, &[]).named(Invitation, text!("palette.decline_invitation")),
        command(reader::OpenInCalendar, &[]).named(Meeting, text!("palette.open_in_calendar")),
        command(inbox::FocusSearch, &[("/", TYPING_FREE)])
            .named(Always, text!("palette.search"))
            .listed(MoveAround, 3, "keyboard.search"),
        command(inbox::CheckForMail, &[(keys::CHECK_MAIL, WINDOW_KEY_CONTEXT)])
            .named(Always, text!("action.check_mail"))
            .listed(Anywhere, 2, "keyboard.check_mail"),
        command(inbox::ToggleDoNotDisturb, &[("shift-d", TYPING_FREE)])
            .named(Notifying(true), text!("palette.do_not_disturb_on"))
            .named(Notifying(false), text!("palette.do_not_disturb_off")),
        command(inbox::ResumeNotifications, &[]).named(Paused(true), pause_label(true)),
        command(inbox::PauseUntilTomorrow, &[]).named(Paused(false), pause_label(false)),
        command(inbox::AddAccount, &[]).named(Always, text!("palette.add_account")),
        command(inbox::ImportMail, &[]).named(Always, text!("palette.import")),
        command(inbox::OpenContacts, &[]).named(Always, text!("palette.contacts")),
        command(inbox::OpenSettings, &[(keys::SETTINGS, WINDOW_KEY_CONTEXT)])
            .named(SettingsClosed, text!("palette.settings"))
            .listed(Anywhere, 1, "keyboard.settings"),
        command(inbox::ShowKeyboard, &[("?", OUTSIDE_TEXT_CONTEXT)])
            .named(Always, text!("keyboard.title"))
            .listed(Anywhere, 3, "keyboard.this_sheet"),
        command(inbox::OpenPalette, &[(keys::PALETTE, WINDOW_KEY_CONTEXT)]).listed(
            Anywhere,
            0,
            "keyboard.palette",
        ),
        command(inbox::FocusMessageList, &[("escape", WINDOW_KEY_CONTEXT)]).listed(
            MoveAround,
            2,
            "keyboard.back",
        ),
        command(inbox::FocusNextPane, &[("f6", WINDOW_KEY_CONTEXT)]),
        command(inbox::ApproveAgentSend, &[(keys::APPROVE, TYPING_FREE)]),
        command(inbox::RejectAgentSend, &[(keys::REJECT, TYPING_FREE)]),
        command(SelectDown, &[("j", LIST)]).listed(MoveAround, 0, "keyboard.next_previous"),
        command(SelectUp, &[("k", LIST)]).listed(MoveAround, 0, "keyboard.next_previous"),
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
        command(compose::Send, &[(keys::SEND, COMPOSE)]).listed(Write, 4, "keyboard.send"),
        command(compose::SendLater, &[(keys::SEND_LATER, COMPOSE)]),
        command(compose::Close, &[("escape", COMPOSE)]),
        command(compose::NextDraft, &[(keys::NEXT_DRAFT, COMPOSE)]),
        command(compose::PreviousDraft, &[(keys::PREVIOUS_DRAFT, COMPOSE)]),
        command(compose::AttachFiles, &[(keys::ATTACH, COMPOSE)]).listed(Write, 5, "keyboard.attach"),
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
        let keyless: [&dyn Action; 21] = [
            &inbox::MarkAllRead,
            &inbox::NewFolder,
            &inbox::ShowSnoozed,
            &inbox::ShowScheduled,
            &inbox::MoveCompose,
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
            &inbox::OpenContacts,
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
