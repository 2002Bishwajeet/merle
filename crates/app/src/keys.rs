//! The app's chords with the platform's command key, Cmd on macOS and Ctrl elsewhere, kept in
//! one table so that none binds the other platform's modifier.

/// `key` with Cmd on macOS and Ctrl elsewhere.
macro_rules! command {
    ($key:literal) => {
        if $crate::MACOS {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}
#[cfg(test)]
pub(crate) use command;

pub(crate) const PALETTE: &str = command!("k");
/// The input and the list send the same keys as a secondary Enter, so they search the server from there too.
pub(crate) const SERVER_SEARCH: &str = command!("enter");
pub(crate) const COPY: &str = command!("c");
pub(crate) const SELECT_ALL: &str = command!("a");
pub(crate) const FIND: &str = command!("f");
pub(crate) const SETTINGS: &str = command!(",");
/// Apple Mail's Get New Mail.
pub(crate) const CHECK_MAIL: &str = command!("shift-n");
pub(crate) const PRINT: &str = command!("p");
pub(crate) const APPROVE: &str = command!("shift-enter");
pub(crate) const REJECT: &str = command!("shift-backspace");
pub(crate) const UNDO: &str = command!("z");
pub(crate) const SEND: &str = command!("enter");
pub(crate) const SEND_LATER: &str = command!("shift-enter");
pub(crate) const ATTACH: &str = command!("shift-a");
pub(crate) const DISCARD: &str = command!("shift-d");
pub(crate) const EDIT_RECIPIENTS: &str = command!("shift-t");
pub(crate) const CHOOSE_FROM: &str = command!("shift-f");
pub(crate) const ENCRYPT: &str = command!("shift-e");
pub(crate) const SIGN: &str = command!("shift-s");
pub(crate) const PLAIN_TEXT: &str = command!("shift-p");
pub(crate) const BOLD: &str = command!("b");
pub(crate) const ITALIC: &str = command!("i");
/// Not the plain K of other editors, which opens the palette from the text too.
pub(crate) const LINK: &str = command!("shift-k");
pub(crate) const BULLETS: &str = command!("shift-8");
pub(crate) const NUMBERS: &str = command!("shift-7");

/// Ctrl on macOS too, where tabs everywhere have these keys and Cmd-Tab is the system's.
pub(crate) const NEXT_DRAFT: &str = "ctrl-tab";
pub(crate) const PREVIOUS_DRAFT: &str = "ctrl-shift-tab";

/// The macOS menu bar's own keys, bound on macOS only.
pub(crate) const NEW_MESSAGE: &str = "cmd-n";
pub(crate) const CLOSE_WINDOW: &str = "cmd-w";
pub(crate) const MINIMIZE: &str = "cmd-m";
pub(crate) const HIDE: &str = "cmd-h";
pub(crate) const QUIT: &str = "cmd-q";

#[cfg(test)]
const TABLE: [&str; 25] = [
    PALETTE,
    SERVER_SEARCH,
    COPY,
    SELECT_ALL,
    FIND,
    SETTINGS,
    CHECK_MAIL,
    PRINT,
    APPROVE,
    REJECT,
    UNDO,
    SEND,
    SEND_LATER,
    ATTACH,
    DISCARD,
    EDIT_RECIPIENTS,
    CHOOSE_FROM,
    ENCRYPT,
    SIGN,
    PLAIN_TEXT,
    BOLD,
    ITALIC,
    LINK,
    BULLETS,
    NUMBERS,
];

#[cfg(test)]
mod tests {
    use gpui_kit::{Keystroke, Modifiers, TestAppContext};

    use super::*;
    use crate::MACOS;

    fn modifiers(chord: &'static str) -> Modifiers {
        Keystroke::parse(chord).unwrap().modifiers
    }

    #[test]
    fn every_chord_in_the_table_uses_cmd_on_macos_and_ctrl_elsewhere() {
        let wrong: Vec<&str> = TABLE
            .into_iter()
            .filter(|&chord| {
                let modifiers = modifiers(chord);
                (modifiers.platform, modifiers.control) != (MACOS, !MACOS)
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[gpui_kit::test]
    fn no_binding_of_the_app_uses_the_other_platforms_command_key(cx: &mut TestAppContext) {
        let ctrl_everywhere = [NEXT_DRAFT, PREVIOUS_DRAFT].map(|chord| Keystroke::parse(chord).unwrap());
        let wrong = cx.update(|cx| {
            gpui_kit::init(cx);
            let kit = cx.key_bindings().borrow().bindings().len();
            crate::init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            keymap
                .bindings()
                .skip(kit)
                .filter(|binding| {
                    binding.keystrokes().iter().any(|keystroke| {
                        let modifiers = keystroke.modifiers();
                        if ctrl_everywhere.contains(keystroke.inner()) {
                            false
                        } else if MACOS {
                            modifiers.control
                        } else {
                            modifiers.platform
                        }
                    })
                })
                .map(|binding| binding.action().name())
                .collect::<Vec<_>>()
        });
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
