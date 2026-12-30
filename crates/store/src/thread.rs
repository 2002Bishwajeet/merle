use std::collections::BTreeMap;

use engine::{AccountId, Envelope};
use rusqlite::{OptionalExtension, Transaction, params};

const REPLY_PREFIXES: [&str; 6] = ["re", "aw", "sv", "fw", "fwd", "wg"];

/// The subject with reply and forward prefixes (`Re:`, `Fwd:`, `Re[2]:`, …) removed, whitespace
/// collapsed and lowercased, and whether any prefix was there.
pub(crate) fn base_subject(subject: &str) -> (String, bool) {
    let mut rest = subject.trim();
    let mut prefixed = false;
    while let Some((prefix, tail)) = rest.split_once(':') {
        let word = prefix
            .trim()
            .trim_end_matches(|c: char| c == ']' || c == '[' || c.is_ascii_digit());
        if !REPLY_PREFIXES.iter().any(|p| word.eq_ignore_ascii_case(p)) {
            break;
        }
        prefixed = true;
        rest = tail;
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    (words.join(" ").to_lowercase(), prefixed)
}

/// A message and the thread it is in.
type Threaded = (u64, u64);

/// Puts the just-inserted message `id`, whose `message_refs` are in, into a thread, so that the
/// threads are the same in whatever order their messages arrive: a message is in the thread of each
/// stored message it names in In-Reply-To or References, and a reply that names none is in the
/// thread of the message before it with the same base subject.
pub(crate) fn assign(
    tx: &Transaction,
    account: AccountId,
    id: u64,
    envelope: &Envelope,
) -> rusqlite::Result<()> {
    let (subject, _) = base_subject(envelope.subject.as_deref().unwrap_or(""));
    tx.prepare_cached("UPDATE messages SET thread_subject = ?1 WHERE id = ?2")?
        .execute(params![subject, id])?;
    let parents = parents(tx, id)?;
    let mut linked = parents.clone();
    let mut regroup_needed = false;
    for (child, only_parent) in children(tx, account, id)? {
        linked.push(child);
        if only_parent && let Some((before, _)) = neighbour(tx, child.0, id, Side::Before)? {
            regroup_needed |= parents.iter().all(|&(parent, _)| parent != before);
        }
    }
    let mut threads: Vec<u64> = linked.into_iter().map(|(_, thread)| thread).collect();
    threads.sort_unstable();
    threads.dedup();
    if regroup_needed {
        return regroup(tx, id, &threads);
    }
    let thread = threads.first().copied().unwrap_or(id);
    let mut merge = tx.prepare_cached("UPDATE messages SET thread_id = ?1 WHERE thread_id = ?2")?;
    for other in threads.iter().skip(1) {
        merge.execute(params![thread, other])?;
    }
    set_thread(tx, id, thread)
}

fn set_thread(tx: &Transaction, id: u64, thread: u64) -> rusqlite::Result<()> {
    tx.prepare_cached("UPDATE messages SET thread_id = ?1 WHERE id = ?2")?
        .execute(params![thread, id])?;
    Ok(())
}

/// The stored messages that `id` names or, for a reply that names none, the one before it with
/// its subject.
fn parents(tx: &Transaction, id: u64) -> rusqlite::Result<Vec<Threaded>> {
    let named: Vec<Threaded> = tx
        .prepare_cached(
            "SELECT DISTINCT p.id, p.thread_id FROM messages m CROSS JOIN message_refs r CROSS JOIN messages p
             WHERE m.id = ?1 AND r.message_id = m.id AND p.account_id = m.account_id
             AND p.message_id = r.ref AND p.id != m.id",
        )?
        .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if named.is_empty() && is_reply(tx, id)? {
        return Ok(neighbour(tx, id, id, Side::Before)?.into_iter().collect());
    }
    Ok(named)
}

fn is_reply(tx: &Transaction, id: u64) -> rusqlite::Result<bool> {
    let (subject, names): (Option<String>, bool) = tx
        .prepare_cached(
            "SELECT subject, EXISTS (SELECT 1 FROM message_refs WHERE message_id = ?1)
             FROM messages WHERE id = ?1",
        )?
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(names || base_subject(subject.as_deref().unwrap_or("")).1)
}

/// The messages that `id` is a parent of, as [`parents`] says, each with whether `id` is the only
/// one: it was then in the thread of the message before it until `id` came.
fn children(tx: &Transaction, account: AccountId, id: u64) -> rusqlite::Result<Vec<(Threaded, bool)>> {
    let mut children: Vec<(Threaded, bool)> = tx
        .prepare_cached(
            "SELECT DISTINCT c.id, c.thread_id, NOT EXISTS (
                 SELECT 1 FROM message_refs o CROSS JOIN messages p
                 WHERE o.message_id = c.id AND p.account_id = ?1 AND p.message_id = o.ref
                 AND p.id NOT IN (c.id, m.id))
             FROM messages m CROSS JOIN message_refs r CROSS JOIN messages c
             WHERE m.id = ?2 AND r.ref = m.message_id AND c.id = r.message_id
             AND c.account_id = ?1 AND c.id != m.id",
        )?
        .query_map(params![account.0, id], |row| {
            Ok(((row.get(0)?, row.get(1)?), row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(after) = neighbour(tx, id, id, Side::After)?
        && children.iter().all(|&(child, _)| child != after)
        && parents(tx, after.0)?.iter().any(|&(parent, _)| parent == id)
    {
        children.push((after, true));
    }
    Ok(children)
}

#[derive(Clone, Copy)]
enum Side {
    Before,
    After,
}

/// The message next to `id` among those with its base subject, passing over `except`. An empty
/// subject has none. Equal dates go by Message-ID, never by the order of arrival.
fn neighbour(tx: &Transaction, id: u64, except: u64, side: Side) -> rusqlite::Result<Option<Threaded>> {
    let (than, order) = match side {
        Side::Before => ("<", "DESC"),
        Side::After => (">", "ASC"),
    };
    // The bound on the date alone is what messages_by_thread_subject can search by.
    tx.prepare_cached(&format!(
        "SELECT n.id, n.thread_id FROM messages m CROSS JOIN messages n
         WHERE m.id = ?1 AND m.thread_subject != '' AND n.id != ?2
         AND n.account_id = m.account_id AND n.thread_subject = m.thread_subject
         AND coalesce(n.date, -1) {than}= coalesce(m.date, -1)
         AND (coalesce(n.date, -1), coalesce(n.message_id, ''), n.id)
             {than} (coalesce(m.date, -1), coalesce(m.message_id, ''), m.id)
         ORDER BY coalesce(n.date, -1) {order}, coalesce(n.message_id, '') {order}, n.id {order} LIMIT 1"
    ))?
    .query_row([id, except], |row| Ok((row.get(0)?, row.get(1)?)))
    .optional()
}

/// Groups the messages of `threads` and the new message `id` anew, each group a thread named after
/// its first message: `id` came between two of them, which may no longer belong together.
fn regroup(tx: &Transaction, id: u64, threads: &[u64]) -> rusqlite::Result<()> {
    let mut group = BTreeMap::from([(id, id)]);
    let mut members = tx.prepare_cached("SELECT id FROM messages WHERE thread_id = ?1")?;
    for thread in threads {
        for member in members.query_map([thread], |row| row.get(0))? {
            let member: u64 = member?;
            group.insert(member, member);
        }
    }
    let members: Vec<u64> = group.keys().copied().collect();
    for &member in &members {
        for (parent, _) in parents(tx, member)? {
            if group.contains_key(&parent) {
                let (a, b) = (first_of(&group, member), first_of(&group, parent));
                group.insert(a.max(b), a.min(b));
            }
        }
    }
    for member in members {
        set_thread(tx, member, first_of(&group, member))?;
    }
    Ok(())
}

/// The first message of the group `id` is in.
fn first_of(group: &BTreeMap<u64, u64>, mut id: u64) -> u64 {
    while let Some(&earlier) = group.get(&id).filter(|&&earlier| earlier != id) {
        id = earlier;
    }
    id
}

#[cfg(test)]
mod tests {
    use super::base_subject;

    #[test]
    fn only_reply_and_forward_prefixes_are_stripped_from_a_subject() {
        for (subject, base, reply) in [
            ("Re: FWD:  re[2]: Lunch  plans", "lunch plans", true),
            ("Lunch plans", "lunch plans", false),
            ("Agenda: Monday", "agenda: monday", false),
            ("Release: 1.0", "release: 1.0", false),
        ] {
            assert_eq!(base_subject(subject), (base.into(), reply), "{subject}");
        }
    }
}
