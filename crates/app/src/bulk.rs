//! What acting on several threads at once, and on folders, decide before they queue anything.

use engine::{AccountId, Messages, StoreMode};
use gpui_kit::SharedString;

/// One batch of `messages` per mailbox, so a selection of many threads is one action each.
pub(crate) fn grouped(
    targets: impl IntoIterator<Item = (AccountId, Messages)>,
) -> Vec<(AccountId, Messages)> {
    let mut groups: Vec<(AccountId, Messages)> = Vec::new();
    for (account, messages) in targets {
        match groups
            .iter_mut()
            .find(|(other, group)| *other == account && group.mailbox == messages.mailbox)
        {
            Some((_, group)) => {
                group.uids.extend(messages.uids);
                group.uids.sort_unstable();
                group.uids.dedup();
            }
            None => groups.push((account, messages)),
        }
    }
    groups
}

/// Marking read or unread several at once: read when any is unread, as for one thread.
pub(crate) fn read_mode(unread: impl IntoIterator<Item = bool>) -> StoreMode {
    match unread.into_iter().any(|unread| unread) {
        true => StoreMode::Add,
        false => StoreMode::Remove,
    }
}

/// Flagging several at once: unflag only when all are flagged.
pub(crate) fn flag_mode(flagged: impl IntoIterator<Item = bool>) -> StoreMode {
    match flagged.into_iter().all(|flagged| flagged) {
        true => StoreMode::Remove,
        false => StoreMode::Add,
    }
}

/// Why `name` can't name a folder under `parent` (the path up to and with the last separator),
/// or `None`. `others` are the full names of the account's other folders. `delimiter` is what the
/// server separates a folder from its parent with, which the name can't hold.
pub(crate) fn name_problem<'a>(
    name: &str,
    parent: &str,
    delimiter: Option<char>,
    others: impl IntoIterator<Item = &'a str>,
) -> Option<SharedString> {
    let name = name.trim();
    if name.is_empty() {
        return Some(text!("folder.no_name"));
    }
    if delimiter.is_some_and(|delimiter| name.contains(delimiter)) {
        return Some(text!("folder.separator"));
    }
    let full = format!("{parent}{name}");
    let taken = others.into_iter().any(|other| other.eq_ignore_ascii_case(&full));
    taken.then(|| text!("folder.exists"))
}

/// `old` with its last name, after the last `delimiter`, replaced by `name`.
pub(crate) fn renamed(old: &str, delimiter: Option<char>, name: &str) -> String {
    let parent = delimiter
        .and_then(|delimiter| old.rfind(delimiter).map(|at| &old[..at + delimiter.len_utf8()]))
        .unwrap_or_default();
    format!("{parent}{}", name.trim())
}

#[cfg(test)]
mod tests {
    use engine::{Uid, UidValidity};

    use super::*;

    fn messages(mailbox: &str, uids: &[u32]) -> Messages {
        Messages {
            mailbox: mailbox.into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: uids.iter().filter_map(|&n| Uid::new(n)).collect(),
        }
    }

    #[test]
    fn threads_of_one_mailbox_are_one_batch() {
        let groups = grouped([
            (AccountId(1), messages("INBOX", &[3, 1])),
            (AccountId(1), messages("INBOX", &[2, 3])),
        ]);
        assert_eq!(groups, [(AccountId(1), messages("INBOX", &[1, 2, 3]))]);
    }

    #[test]
    fn each_account_and_mailbox_has_a_batch_of_its_own() {
        let groups = grouped([
            (AccountId(1), messages("INBOX", &[1])),
            (AccountId(2), messages("INBOX", &[1])),
            (AccountId(1), messages("Lists", &[1])),
        ]);
        assert_eq!(groups.len(), 3);
    }

    #[test]
    fn several_are_marked_read_unless_all_are() {
        assert_eq!(read_mode([false, true]), StoreMode::Add);
        assert_eq!(read_mode([false, false]), StoreMode::Remove);
    }

    #[test]
    fn several_are_flagged_unless_all_are() {
        assert_eq!(flag_mode([true, false]), StoreMode::Add);
        assert_eq!(flag_mode([true, true]), StoreMode::Remove);
    }

    #[test]
    fn a_folder_needs_a_name_that_is_free_and_without_the_separator() {
        let siblings = ["INBOX", "Receipts"];
        assert_eq!(
            name_problem("  ", "", Some('/'), siblings),
            Some("Give the folder a name.".into())
        );
        assert_eq!(
            name_problem("a/b", "", Some('/'), siblings),
            Some("A folder name can't hold that separator.".into())
        );
        assert_eq!(
            name_problem("receipts", "", Some('/'), siblings),
            Some("A folder with that name exists.".into())
        );
        assert_eq!(name_problem(" Taxes ", "", Some('/'), siblings), None);
    }

    #[test]
    fn a_nested_rename_is_checked_against_its_own_parent() {
        let others = ["Bills", "Work/Bills"];
        assert_eq!(
            name_problem("Bills", "Work/", Some('/'), others),
            Some("A folder with that name exists.".into())
        );
        assert_eq!(name_problem("Taxes", "Work/", Some('/'), others), None);
        assert_eq!(name_problem("Bills", "Home/", Some('/'), others), None);
    }

    #[test]
    fn renaming_keeps_the_parent() {
        assert_eq!(renamed("Work/Receipts", Some('/'), " Bills "), "Work/Bills");
        assert_eq!(renamed("Receipts", Some('/'), "Bills"), "Bills");
        assert_eq!(renamed("Receipts", None, "Bills"), "Bills");
    }
}
