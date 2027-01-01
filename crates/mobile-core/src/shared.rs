//! What the [`MailStore`](crate::MailStore)s of this process on one file have in common, as when a check in the
//! background opens the store beside the app: the notices, and what is at work for each account. Another process
//! isn't seen: the apps open their store in one process only.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use crate::notices::Notices;
use crate::sync::Accounts;

static OPEN: Mutex<Vec<(PathBuf, Weak<Shared>)>> = Mutex::new(Vec::new());

pub(crate) struct Shared {
    pub(crate) notices: Notices,
    /// The accounts something from their server is being stored for now.
    pub(crate) syncing: Accounts,
    /// Those with a running sync, which tells of their new mail.
    pub(crate) telling: Accounts,
    /// The messages the news said are waiting for the server, so it says so once for each.
    queued: Mutex<HashSet<u64>>,
}

impl Shared {
    /// That of the store in the file `path`, which is there.
    pub(crate) fn of(path: &Path) -> Arc<Self> {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|(_, shared)| shared.strong_count() > 0);
        let there = open.iter().find(|(there, _)| *there == path);
        if let Some(shared) = there.and_then(|(_, shared)| shared.upgrade()) {
            return shared;
        }
        let shared = Arc::new(Self {
            notices: Notices::beside(&path),
            syncing: Accounts::default(),
            telling: Accounts::default(),
            queued: Mutex::default(),
        });
        open.push((path, Arc::downgrade(&shared)));
        shared
    }

    pub(crate) fn queued(&self) -> MutexGuard<'_, HashSet<u64>> {
        self.queued.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
