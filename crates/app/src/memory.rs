//! Gives memory the app freed back to the system, which glibc and SQLite otherwise keep for later.

use std::time::Duration;

use gpui_kit::App;

use crate::Mail;

/// How long the mail stays quiet before memory is given back. By then the account's idle jobs have
/// closed their store connections, so the pages those cached go too.
pub(crate) const QUIET: Duration = mail_service::IDLE_STORE.saturating_add(Duration::from_secs(2));

/// Has the kept mail give memory back once it is quiet, as when its window closed to the tray.
pub fn give_back_soon(cx: &mut App) {
    if let Some(mail) = crate::kept_mail(cx).cloned() {
        mail.update(cx, Mail::give_memory_back_soon);
    }
}

/// Gives freed memory back to the system, where the allocator keeps it: glibc. It walks the whole
/// heap, so call it off the UI thread.
pub(crate) fn give_back() {
    #[cfg(test)]
    GIVEN_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        #[allow(unsafe_code)]
        // SAFETY: `malloc_trim` may be called at any time, from any thread; it touches free memory only.
        unsafe {
            libc::malloc_trim(0);
        }
    }
}

#[cfg(test)]
static GIVEN_BACK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How often this process gave memory back.
#[cfg(test)]
pub(crate) fn given_back() -> usize {
    GIVEN_BACK.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use engine::{AccountId, SyncEvent};
    use gpui_kit::{Entity, TestAppContext};

    use super::*;
    use crate::Profile;

    fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Mail>, AccountId) {
        let directory = tempfile::tempdir().unwrap();
        let mail = cx
            .update(|cx| Mail::open(Profile::scratch(directory.path()), cx))
            .unwrap();
        let account = mail.update(cx, |mail, cx| {
            let account = crate::demo::seed(mail.store_mut(), 200).unwrap();
            mail.reload(cx);
            account
        });
        cx.run_until_parked();
        (directory, mail, account)
    }

    /// How often memory was given back once `time` more has passed.
    fn given_back_after(cx: &mut TestAppContext, time: Duration) -> usize {
        cx.executor().advance_clock(time);
        cx.run_until_parked();
        given_back()
    }

    #[gpui_kit::test]
    fn an_account_in_step_gives_memory_back_once_it_is_quiet(cx: &mut TestAppContext) {
        let (_directory, mail, account) = open(cx);
        let cached = |cx: &mut TestAppContext| mail.update(cx, |mail, _| mail.store().page_cache_bytes());
        mail.update(cx, |mail, cx| mail.report_sync(account, SyncEvent::Watching, cx));
        let before = (given_back_after(cx, QUIET / 2), cached(cx));
        let after = (given_back_after(cx, QUIET / 2), cached(cx));
        assert_eq!((before.0, after.0), (0, 1));
        assert!(
            after.1 < before.1 / 2,
            "{} bytes of pages, then {}",
            before.1,
            after.1
        );
    }

    #[gpui_kit::test]
    fn repeated_triggers_give_memory_back_once(cx: &mut TestAppContext) {
        let (_directory, mail, account) = open(cx);
        let report = |cx: &mut TestAppContext, event| {
            mail.update(cx, |mail, cx| mail.report_sync(account, event, cx));
        };
        report(cx, SyncEvent::Watching);
        report(cx, SyncEvent::Watching);
        let halfway = given_back_after(cx, QUIET / 2);
        report(
            cx,
            SyncEvent::Progress {
                mailbox: "INBOX".into(),
                done: 1,
                total: 2,
            },
        );
        let busy = given_back_after(cx, QUIET / 2);
        let quiet = given_back_after(cx, QUIET / 2);
        assert_eq!(
            [halfway, busy, quiet, given_back_after(cx, 10 * QUIET)],
            [0, 0, 1, 1]
        );
    }

    #[gpui_kit::test]
    fn a_window_closed_to_the_tray_gives_memory_back(cx: &mut TestAppContext) {
        let (_directory, mail, _account) = open(cx);
        cx.update(|cx| {
            crate::keep_mail(mail, cx);
            give_back_soon(cx);
        });
        assert_eq!([given_back(), given_back_after(cx, QUIET)], [0, 1]);
    }
}
