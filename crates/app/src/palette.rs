//! The command palette (Ctrl-K, or Cmd-K on macOS): the main window's actions with their keys,
//! and a way to every mailbox, filtered as you type (docs/DESIGN.md, "Keyboard everything").

use std::rc::Rc;

use engine::{Category, MailboxId};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{WindowExt as _, h_flex};
use gpui_kit::{
    Action, App, AppContext as _, FocusHandle, ParentElement as _, SharedString, Styled as _, WeakEntity,
    Window,
};

use crate::inbox::{Inbox, Place, WINDOW_KEY_CONTEXT};

pub(crate) enum Run {
    /// Dispatched to the message list, or Settings while they are open, as if its key were
    /// pressed there.
    Action(Box<dyn Action>),
    Go(Place),
    /// Moves the selected threads there.
    Move(MailboxId),
    /// Shows the Inbox's mail of that category.
    Show(Category),
    /// Files the selected threads under that category.
    File(Category),
    /// Sets the undo-send window to this many seconds.
    UndoSend(u32),
}

pub(crate) struct Entry {
    pub(crate) label: SharedString,
    pub(crate) run: Run,
}

impl Entry {
    pub(crate) fn action(label: impl Into<SharedString>, action: impl Action) -> Entry {
        Entry {
            label: label.into(),
            run: Run::Action(Box::new(action)),
        }
    }
}

/// Opens the palette over the window. A chosen action goes to `target`, the focus of what is
/// drawn under it: the message list, or what covers it.
pub(crate) fn open(
    placeholder: SharedString,
    entries: Vec<Entry>,
    inbox: WeakEntity<Inbox>,
    target: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx.new(|cx| CommandState::new(window, cx));
    let entries = Rc::new(entries);
    let palette = state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let items: Vec<_> = entries.iter().map(item).collect();
        let (entries, inbox, target) = (entries.clone(), inbox.clone(), target.clone());
        dialog.close_button(false).child(
            Command::new(&palette)
                .items(items)
                .placeholder(placeholder.clone())
                .on_confirm(move |index, window, cx| {
                    window.close_dialog(cx);
                    match entries.get(index.row).map(|entry| &entry.run) {
                        Some(Run::Action(action)) => {
                            let (action, target) = (action.boxed_clone(), target.clone());
                            window.defer(cx, move |window, cx| {
                                target.dispatch_action(action.as_ref(), window, cx);
                            });
                        }
                        Some(Run::Go(place)) => {
                            let (place, inbox) = (*place, inbox.clone());
                            window.defer(cx, move |window, cx| {
                                inbox.update(cx, |inbox, cx| inbox.select(place, window, cx)).ok();
                            });
                        }
                        Some(Run::Move(mailbox)) => {
                            let (mailbox, inbox) = (*mailbox, inbox.clone());
                            window.defer(cx, move |window, cx| {
                                inbox
                                    .update(cx, |inbox, cx| inbox.move_selection_to(mailbox, window, cx))
                                    .ok();
                            });
                        }
                        Some(Run::Show(category)) => {
                            let (category, inbox) = (*category, inbox.clone());
                            window.defer(cx, move |window, cx| {
                                inbox
                                    .update(cx, |inbox, cx| inbox.show_category(category, window, cx))
                                    .ok();
                            });
                        }
                        Some(Run::File(category)) => {
                            let (category, inbox) = (*category, inbox.clone());
                            window.defer(cx, move |window, cx| {
                                inbox
                                    .update(cx, |inbox, cx| inbox.file_selection(category, window, cx))
                                    .ok();
                            });
                        }
                        Some(Run::UndoSend(seconds)) => {
                            let (seconds, inbox) = (*seconds, inbox.clone());
                            window.defer(cx, move |window, cx| {
                                inbox
                                    .update(cx, |inbox, cx| inbox.set_undo_send(seconds, window, cx))
                                    .ok();
                            });
                        }
                        None => {}
                    }
                }),
        )
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

/// The palette resolves keys from its own focus, which is outside the main window's key context,
/// so each row shows its key itself.
fn item(entry: &Entry) -> CommandItem {
    let label = entry.label.clone();
    let action = match &entry.run {
        Run::Action(action) => Some(action.boxed_clone()),
        Run::Go(_) | Run::Move(_) | Run::Show(_) | Run::File(_) | Run::UndoSend(_) => None,
    };
    CommandItem::new().label(label.clone()).child(move |window, _| {
        let key = action
            .as_ref()
            .and_then(|action| Kbd::binding_for_action(action.as_ref(), Some(WINDOW_KEY_CONTEXT), window));
        h_flex()
            .w_full()
            .justify_between()
            .child(label.clone())
            .children(key)
    })
}
