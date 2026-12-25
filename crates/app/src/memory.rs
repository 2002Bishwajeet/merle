//! Gives memory the app freed back to the system, which glibc and SQLite otherwise keep for later.

use std::time::Duration;

use gpui_kit::App;

use crate::Mail;

/// How long the mail stays quiet before memory is given back. By then the account's idle jobs have
/// closed their store connections, so the pages those cached go too.
pub(crate) const QUIET: Duration = mail_service::IDLE_STORE.saturating_add(Duration::from_secs(2));

/// Has glibc hand large buffers back as they are freed. By itself it raises the size it does that from
/// each time one is freed, up to 32 MB, and keeps twice as much free at the end of every thread's heap,
/// which [`give_back`] can't reach: `malloc_trim` cuts the end of the main heap only. Call early in
/// `main`. Ported from Aviary's `tune_allocator`, with its sizes.
pub fn limit_kept_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        const MMAP_THRESHOLD: libc::c_int = 1024 * 1024;
        const TRIM_THRESHOLD: libc::c_int = 4 * 1024 * 1024;
        #[allow(unsafe_code)]
        // SAFETY: `mallopt` takes these two parameters with any size and may be called at any time.
        unsafe {
            libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
            libc::mallopt(libc::M_TRIM_THRESHOLD, TRIM_THRESHOLD);
        }
    }
}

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

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn a_threads_heap_gives_back_what_is_freed_after_a_large_buffer_was() {
        #[allow(unsafe_code)]
        // SAFETY: `mallinfo2` only reads the allocator's counters, under its locks.
        let in_heaps = || unsafe { libc::mallinfo2() }.arena;
        limit_kept_memory();
        drop(vec![1_u8; 16 << 20]);
        let kept = std::thread::spawn(move || {
            let before = in_heaps();
            drop((0..40).map(|_| vec![1_u8; 512 << 10]).collect::<Vec<_>>());
            in_heaps().saturating_sub(before)
        });
        let kept = kept.join().unwrap();
        assert!(kept < 8 << 20, "{kept} bytes");
    }

    #[gpui_kit::test]
    fn an_account_in_step_gives_memory_back_once_it_is_quiet(cx: &mut TestAppContext) {
        let (_directory, mail, account) = open(cx);
        mail.update(cx, |mail, cx| mail.report_sync(account, SyncEvent::Watching, cx));
        let halfway = given_back_after(cx, QUIET / 2);
        let read = mail.update(cx, |mail, _| {
            assert_eq!(mail.store().damage().unwrap(), [""; 0], "reads every page");
            mail.store().page_cache_bytes()
        });
        let quiet = given_back_after(cx, QUIET / 2);
        let kept = mail.update(cx, |mail, _| mail.store().page_cache_bytes());
        assert_eq!([halfway, quiet], [0, 1]);
        assert!(kept < read / 2, "{read} bytes of pages, then {kept}");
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
