//! The app's chords with the platform's command key, Cmd on macOS and Ctrl elsewhere, kept in
//! one table so that none binds the other platform's modifier.

/// `key` with Cmd on macOS and Ctrl elsewhere.
macro_rules! command {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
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
pub(crate) const FIND: &str = command!("f");
pub(crate) const SETTINGS: &str = command!(",");
pub(crate) const APPROVE: &str = command!("shift-enter");
pub(crate) const REJECT: &str = command!("shift-backspace");
pub(crate) const UNDO: &str = command!("z");
pub(crate) const SEND: &str = command!("enter");
pub(crate) const SEND_LATER: &str = command!("shift-enter");
pub(crate) const ATTACH: &str = command!("shift-a");
pub(crate) const DISCARD: &str = command!("shift-d");
pub(crate) const EDIT_RECIPIENTS: &str = command!("shift-t");
pub(crate) const ENCRYPT: &str = command!("shift-e");
pub(crate) const SIGN: &str = command!("shift-s");
pub(crate) const PLAIN_TEXT: &str = command!("shift-p");
pub(crate) const BOLD: &str = command!("b");
pub(crate) const ITALIC: &str = command!("i");
pub(crate) const LINK: &str = command!("k");
pub(crate) const BULLETS: &str = command!("shift-8");
pub(crate) const NUMBERS: &str = command!("shift-7");

/// The macOS app menu's own keys, bound on macOS only.
pub(crate) const HIDE: &str = "cmd-h";
pub(crate) const QUIT: &str = "cmd-q";

#[cfg(test)]
const TABLE: [&str; 21] = [
    PALETTE,
    SERVER_SEARCH,
    COPY,
    FIND,
    SETTINGS,
    APPROVE,
    REJECT,
    UNDO,
    SEND,
    SEND_LATER,
    ATTACH,
    DISCARD,
    EDIT_RECIPIENTS,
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

    const MACOS: bool = cfg!(target_os = "macos");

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

    #[test]
    fn settings_is_the_command_key_and_comma() {
        let settings = Keystroke::parse(SETTINGS).unwrap();
        let command = if MACOS {
            Modifiers::command()
        } else {
            Modifiers::control()
        };
        assert_eq!((settings.key.as_str(), settings.modifiers), (",", command));
    }

    #[test]
    fn hide_and_quit_are_cmd_h_and_cmd_q() {
        let keys = [HIDE, QUIT].map(|chord| Keystroke::parse(chord).unwrap());
        assert_eq!(
            keys.map(|key| (key.key, key.modifiers)),
            [
                ("h".into(), Modifiers::command()),
                ("q".into(), Modifiers::command())
            ]
        );
    }

    #[gpui_kit::test]
    fn no_binding_of_the_app_uses_the_other_platforms_command_key(cx: &mut TestAppContext) {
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
                        if MACOS {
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
