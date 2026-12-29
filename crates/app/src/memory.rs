//! Gives memory the app freed back to the system, which the allocator and SQLite otherwise keep for later.

use std::time::Duration;

use gpui_kit::{App, Window};

/// How long the mail stays quiet before memory is given back. By then the account's idle jobs have
/// closed their store connections, so the pages those cached go too.
pub(crate) const QUIET: Duration = mail_service::IDLE_STORE.saturating_add(Duration::from_secs(2));

/// How long an open window goes unused before memory and the program's code are given back.
pub(crate) const REST: Duration = Duration::from_secs(60);

/// How long a window is minimised before what it draws with is given back.
pub(crate) const MINIMISED: Duration = Duration::from_secs(10);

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

/// Turns transparent huge pages off for this process, on Linux. Where the system sets them to
/// `always`, the kernel can make 2 MB resident around a few touched bytes, which added 40 to 50 MB to
/// some runs (#787). Call beside [`limit_kept_memory`], before other threads start. Programs started
/// later inherit it, but not those GPUI starts to open a link or a file.
pub fn turn_off_huge_pages() -> std::io::Result<()> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        set_huge_pages_off(true)?;
        gpui_linux::before_launch(give_huge_pages_back);
    }
    Ok(())
}

/// Has the program `command` starts use huge pages as the system says, not as Merle does.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn give_huge_pages_back(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt as _;

    #[allow(unsafe_code)]
    // SAFETY: between fork and exec the closure makes one system call, which allocates nothing and
    // takes no lock.
    unsafe {
        // A refusal means Merle couldn't turn them off either, so the program starts all the same.
        command.pre_exec(|| {
            let _ = set_huge_pages_off(false);
            Ok(())
        });
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn set_huge_pages_off(off: bool) -> std::io::Result<()> {
    let (off, unused): (libc::c_ulong, libc::c_ulong) = (off.into(), 0);
    #[allow(unsafe_code)]
    // SAFETY: `PR_SET_THP_DISABLE` takes a flag and three zeros, and changes only how the kernel
    // backs this process's memory.
    let done = unsafe { libc::prctl(libc::PR_SET_THP_DISABLE, off, unused, unused, unused) };
    if done == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Has the kept mail give memory back once it is quiet, as when a window closed to the tray. With no
/// window left, the program's own code is handed back then too.
pub fn give_back_soon(cx: &mut App) {
    if let Some(mail) = crate::kept_mail(cx).cloned() {
        let closed = cx.windows().is_empty();
        mail.update(cx, |mail, cx| {
            mail.code_unused |= closed;
            mail.give_memory_back_soon(cx);
        });
    }
}

/// Has the kept mail give memory back at once for each of the system's `warnings` that memory runs
/// short, and once only for those that come within [`QUIET`].
#[cfg(target_os = "linux")]
pub(crate) async fn heed<T>(warnings: impl futures_util::Stream<Item = T>, cx: &gpui_kit::AsyncApp) {
    use futures_util::{FutureExt as _, StreamExt as _};

    let mut warnings = std::pin::pin!(warnings);
    while warnings.next().await.is_some() {
        cx.update(|cx| {
            if let Some(mail) = crate::kept_mail(cx).cloned() {
                mail.update(cx, |mail, cx| mail.give_memory_back(false, cx));
            }
        });
        cx.background_executor().timer(QUIET).await;
        while warnings.next().now_or_never().flatten().is_some() {}
    }
}

/// Whether `window` is put away, so that nothing shows it. macOS also calls a window hidden while others
/// cover it, but Mission Control shows it then.
pub(crate) fn minimised(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    if !crate::desktop::any_window_miniaturized() {
        return false;
    }
    !window.is_visible()
}

/// Gives back the buffers and the images on the GPU that minimised windows drew with. They make them
/// again for the next frame, all of which has to be drawn anew. Call it on the UI thread.
pub(crate) fn give_graphics_back() {
    #[cfg(test)]
    GRAPHICS_GIVEN_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(target_os = "linux")]
    gpui_linux::release_hidden_graphics();
    #[cfg(target_os = "macos")]
    gpui_apple::release_hidden_graphics();
    #[cfg(windows)]
    gpui_d3d11::release_hidden_graphics();
}

/// Gives freed memory back to the system, where the allocator keeps it: glibc and macOS. It walks
/// the whole heap, so call it off the UI thread.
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
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)]
    {
        // From <malloc/malloc.h>; the `libc` crate doesn't have it.
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: it may be called at any time, from any thread, and touches free memory only. No zone
        // means all of them, and a goal of 0 as much as there is.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// Drops the pages of the program's own file that are still as the disk has them, on Linux: after a
/// start most of its code is resident and a Merle in the tray runs little of it. Linux reads a page
/// again when it is needed. Call it off the UI thread. Returns the bytes named to the kernel.
pub(crate) fn give_code_back() -> usize {
    #[cfg(test)]
    CODE_GIVEN_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[allow(unused_mut)] // guard: only Linux adds to it
    let mut dropped = 0;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let ours = give_code_back as *const () as usize;
        let Ok(smaps) = std::fs::read_to_string("/proc/self/smaps") else {
            return 0;
        };
        for range in unchanged_code(&smaps, ours) {
            #[allow(unsafe_code)]
            // SAFETY: `range` is a private mapping of the program's own file that nothing may write
            // and nothing wrote, so the pages read again from disk hold the same bytes. It stays
            // mapped while the program runs.
            let done = unsafe {
                libc::madvise(
                    std::ptr::without_provenance_mut(range.start),
                    range.len(),
                    libc::MADV_DONTNEED,
                )
            };
            if done == 0 {
                dropped += range.len();
            }
        }
    }
    dropped
}

/// The mappings in `smaps` (`/proc/self/smaps`) of the file that holds the address `ours`, which are
/// readable, private and not writable, and no page of which was ever written. The loader writes the
/// relocations into pages it then makes read-only: they are anonymous, or in swap, and dropping them
/// would lose what it wrote.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
fn unchanged_code(smaps: &str, ours: usize) -> Vec<std::ops::Range<usize>> {
    struct Mapping<'a> {
        range: std::ops::Range<usize>,
        permissions: &'a str,
        file: (&'a str, &'a str),
        written: bool,
    }
    let mut mappings: Vec<Mapping> = Vec::new();
    for line in smaps.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(first) = fields.next() else {
            continue;
        };
        // A field of the mapping above, as `Anonymous:  4 kB`.
        if let Some(name) = first.strip_suffix(':') {
            if matches!(name, "Anonymous" | "Swap")
                && fields.next() != Some("0")
                && let Some(mapping) = mappings.last_mut()
            {
                mapping.written = true;
            }
            continue;
        }
        let range = first.split_once('-').and_then(|(start, end)| {
            let at = |hex| usize::from_str_radix(hex, 16).ok();
            Some(at(start)?..at(end)?)
        });
        let permissions = fields.next();
        let (device, inode) = (fields.nth(1), fields.next());
        if let (Some(range), Some(permissions), Some(device), Some(inode)) =
            (range, permissions, device, inode)
        {
            mappings.push(Mapping {
                range,
                permissions,
                file: (device, inode),
                written: false,
            });
        }
    }
    let Some(file) = mappings
        .iter()
        .find(|mapping| mapping.range.contains(&ours))
        .map(|mapping| mapping.file)
        .filter(|&(_, inode)| inode != "0")
    else {
        return Vec::new();
    };
    mappings
        .into_iter()
        .filter(|mapping| {
            let permissions = mapping.permissions.as_bytes();
            mapping.file == file && !mapping.written && matches!(permissions, [b'r', b'-', _, b'p'])
        })
        .map(|mapping| mapping.range)
        .collect()
}

#[cfg(test)]
static GIVEN_BACK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static CODE_GIVEN_BACK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static GRAPHICS_GIVEN_BACK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How often this process gave memory back.
#[cfg(test)]
pub(crate) fn given_back() -> usize {
    GIVEN_BACK.load(std::sync::atomic::Ordering::Relaxed)
}

/// How often this process gave back what minimised windows drew with.
#[cfg(test)]
pub(crate) fn graphics_given_back() -> usize {
    GRAPHICS_GIVEN_BACK.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use engine::{AccountId, SyncEvent};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext, WindowVisibility, point,
    };

    use super::*;
    use crate::{Mail, Profile};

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

    /// The `THP_enabled` line of a `/proc/<pid>/status`.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn huge_pages_line(status: &str) -> Option<&str> {
        status.lines().find(|line| line.starts_with("THP_enabled:"))
    }

    /// Runs `test` of this module in a process of its own, where turning huge pages off reaches no
    /// other test. Returns whether this is that process.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn in_own_process(test: &str) -> bool {
        in_own_process_with_path(test, None)
    }

    /// [`in_own_process`], with `path` as that process's `PATH`.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn in_own_process_with_path(test: &str, path: Option<&std::path::Path>) -> bool {
        const CHILD: &str = "MERLE_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            return true;
        }
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([&format!("memory::tests::{test}"), "--exact"])
            .env(CHILD, "1");
        if let Some(path) = path {
            command.env("PATH", path);
        }
        let output = command.output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && said.contains("1 passed"), "{output:?}");
        false
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn merle_runs_without_huge_pages() {
        if !in_own_process("merle_runs_without_huge_pages") {
            return;
        }
        turn_off_huge_pages().unwrap();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        assert_eq!(huge_pages_line(&status), Some("THP_enabled:\t0"));
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn gpui_starts_a_program_with_huge_pages_again() {
        use std::os::unix::fs::PermissionsExt as _;

        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("xdg-open");
        let body = "#!/bin/sh\n/bin/cat /proc/self/status > \"$1.part\" && /bin/mv \"$1.part\" \"$1\"\n";
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !in_own_process_with_path(
            "gpui_starts_a_program_with_huge_pages_again",
            Some(directory.path()),
        ) {
            return;
        }
        turn_off_huge_pages().unwrap();
        let status = std::path::PathBuf::from(std::env::var_os("PATH").unwrap()).join("status");
        let platform = gpui_linux::linux_platform(gpui_kit::WindowingModes::HEADLESS);
        platform.open_with_system(&status);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !status.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let status = std::fs::read_to_string(&status).unwrap();
        assert_eq!(huge_pages_line(&status), Some("THP_enabled:\t1"));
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

    #[cfg(target_os = "linux")]
    #[gpui_kit::test]
    fn a_shortage_of_memory_gives_it_back_at_once_and_once_for_repeated_warnings(cx: &mut TestAppContext) {
        let (_directory, mail, _account) = in_tray(cx);
        let read = mail.update(cx, |mail, _| {
            assert_eq!(mail.store().damage().unwrap(), [""; 0], "reads every page");
            mail.store().page_cache_bytes()
        });
        let (system, warnings) = async_channel::unbounded();
        cx.update(|cx| cx.spawn(async move |cx| heed(warnings, cx).await).detach());
        let mut warned_after = |time| {
            let given = given_back_after(cx, time);
            system.send_blocking(()).unwrap();
            [given, given_back_after(cx, Duration::ZERO)]
        };
        let given = [Duration::ZERO, QUIET / 2, QUIET].map(&mut warned_after);
        let kept = mail.update(cx, |mail, _| mail.store().page_cache_bytes());
        assert_eq!(given, [[0, 1], [1, 1], [1, 2]]);
        assert!(kept < read / 2, "{read} bytes of pages, then {kept}");
    }

    fn code_given_back() -> usize {
        CODE_GIVEN_BACK.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A profile whose mail is kept, with no window, as in the tray.
    fn in_tray(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Mail>, AccountId) {
        let (directory, mail, account) = open(cx);
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
            crate::keep_mail(mail.clone(), cx);
        });
        (directory, mail, account)
    }

    #[gpui_kit::test]
    fn memory_and_code_are_given_back_once_for_each_closing(cx: &mut TestAppContext) {
        let (_directory, mail, account) = in_tray(cx);
        cx.update(give_back_soon);
        let before = given_back();
        let after = |cx: &mut TestAppContext| {
            given_back_after(cx, QUIET);
            code_given_back()
        };
        let closed = after(cx);
        assert_eq!([before, given_back()], [0, 1]);
        mail.update(cx, |mail, cx| mail.report_sync(account, SyncEvent::Watching, cx));
        let synced = after(cx);
        cx.update(give_back_soon);
        let closed_again = after(cx);
        assert_eq!([closed, synced, closed_again], [1, 1, 2]);
    }

    #[gpui_kit::test]
    fn code_is_kept_while_a_window_is_open_or_on_its_way(cx: &mut TestAppContext) {
        let (_directory, _mail, _account) = in_tray(cx);
        cx.update(|cx| {
            give_back_soon(cx);
            cx.set_global(crate::MainWindow::Opening(None));
        });
        given_back_after(cx, QUIET);
        let coming = code_given_back();
        cx.update(|cx| {
            cx.remove_global::<crate::MainWindow>();
            give_back_soon(cx);
            crate::open_inbox(None, cx);
        });
        cx.run_until_parked();
        given_back_after(cx, QUIET);
        let open = code_given_back();
        cx.update(give_back_soon);
        given_back_after(cx, QUIET);
        assert_eq!([coming, open, code_given_back()], [0, 0, 0]);
    }

    /// An open window, drawn once so that it listens for the pointer.
    fn open_window(cx: &mut TestAppContext) -> gpui_kit::AnyWindowHandle {
        cx.update(|cx| crate::open_inbox(None, cx));
        cx.run_until_parked();
        let window = cx.windows()[0];
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        window
    }

    #[gpui_kit::test]
    fn code_is_given_back_once_an_open_window_has_rested(cx: &mut TestAppContext) {
        let (_directory, _mail, _account) = in_tray(cx);
        let window = open_window(cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        let after = |cx: &mut TestAppContext, time| {
            given_back_after(cx, time);
            code_given_back()
        };
        let second = Duration::from_secs(1);
        // Opening the window counts as use.
        let opened = [after(cx, REST - second), after(cx, second)];
        let rested = after(cx, 10 * REST);
        assert_eq!([opened[0], opened[1], rested], [0, 1, 1]);
        let pointer = Point::<Pixels>::default();
        let uses: [&dyn Fn(&mut VisualTestContext); 4] = [
            &|window| window.simulate_keystrokes("f12"),
            &|window| window.simulate_mouse_move(pointer, None, Modifiers::default()),
            &|window| window.simulate_click(pointer, Modifiers::default()),
            &|window| {
                window.simulate_event(ScrollEvent {
                    position: pointer,
                    delta: ScrollDelta::Lines(point(0., -1.)),
                    ..Default::default()
                });
            },
        ];
        for (given, used) in (1..).zip(uses) {
            used(&mut visual);
            // Used again halfway, which starts the minute again.
            let halfway = after(cx, REST / 2);
            used(&mut visual);
            let not_yet = after(cx, REST - second);
            let at_rest = after(cx, second);
            assert_eq!([halfway, not_yet, at_rest], [given, given, given + 1]);
        }
    }

    #[gpui_kit::test]
    fn a_rested_window_gives_memory_and_the_page_cache_back(cx: &mut TestAppContext) {
        let (_directory, mail, _account) = in_tray(cx);
        open_window(cx);
        let read = mail.update(cx, |mail, _| {
            assert_eq!(mail.store().damage().unwrap(), [""; 0], "reads every page");
            mail.store().page_cache_bytes()
        });
        let second = Duration::from_secs(1);
        let given = [
            given_back_after(cx, REST - second),
            given_back_after(cx, second),
            given_back_after(cx, 10 * REST),
        ];
        let kept = mail.update(cx, |mail, _| mail.store().page_cache_bytes());
        assert_eq!(given, [0, 1, 1]);
        assert!(kept < read / 2, "{read} bytes of pages, then {kept}");
    }

    #[gpui_kit::test]
    fn code_is_kept_while_a_sync_a_send_or_an_import_is_under_way(cx: &mut TestAppContext) {
        let (_directory, mail, account) = in_tray(cx);
        open_window(cx);
        let after = |cx: &mut TestAppContext, time| {
            given_back_after(cx, time);
            code_given_back()
        };
        let importing = mail.read_with(cx, |mail, _| mail.importing());
        let during_import = after(cx, 2 * REST);
        drop(importing);
        let watching = |cx: &mut TestAppContext| {
            mail.update(cx, |mail, cx| mail.report_sync(account, SyncEvent::Watching, cx));
        };
        mail.update(cx, |mail, cx| {
            let done = SyncEvent::Progress {
                mailbox: "INBOX".into(),
                done: 1,
                total: 2,
            };
            mail.report_sync(account, done, cx);
        });
        let during_sync = after(cx, 2 * REST);
        watching(cx);
        let just_in_step = after(cx, QUIET / 2);
        // In step already, so only the report itself holds the next check back.
        watching(cx);
        let not_quiet_yet = after(cx, QUIET / 2);
        let quiet = after(cx, 2 * QUIET);
        let synced = [during_import, during_sync, just_in_step, not_quiet_yet, quiet];
        assert_eq!(synced, [0, 0, 0, 0, 1]);

        cx.executor().allow_parking();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        mail.update(cx, |mail, _| mail.sync_with(&server));
        watching(cx);
        let draft = |id| engine::LocalDraft {
            to: vec![engine::Address {
                name: None,
                email: "grace@example.org".into(),
            }],
            ..engine::LocalDraft::new(
                id,
                account,
                engine::Address {
                    name: None,
                    email: "ada@example.org".into(),
                },
            )
        };
        mail.update(cx, |mail, cx| {
            mail.window_used(cx);
            mail.send(draft(1), cx).unwrap();
        });
        let during_send = after(cx, 2 * REST);
        mail.update(cx, |mail, cx| {
            mail.sent_or_not(account, 1, mail_service::Sending::Sent, cx);
        });
        let sent = after(cx, 2 * QUIET);
        // Already due, and the window's `sending` never hears of it.
        mail.update(cx, |mail, cx| {
            mail.unsend(1, cx).unwrap();
            mail.window_used(cx);
            let due = std::time::SystemTime::now() - REST;
            mail.schedule(draft(2), due, cx).unwrap();
        });
        let during_scheduled = after(cx, 2 * REST);
        mail.update(cx, |mail, cx| mail.unsend(2, cx)).unwrap();
        let taken_back = after(cx, 2 * QUIET);
        assert_eq!([during_send, sent, during_scheduled, taken_back], [1, 2, 2, 3]);
    }

    /// How often a minimised window's graphics were given back once `time` more has passed.
    fn graphics_given_back_after(cx: &mut TestAppContext, time: Duration) -> usize {
        given_back_after(cx, time);
        graphics_given_back()
    }

    #[gpui_kit::test]
    fn a_minimised_window_gives_memory_back_after_ten_seconds(cx: &mut TestAppContext) {
        let (_directory, _mail, _account) = in_tray(cx);
        let window = open_window(cx);
        given_back_after(cx, 2 * QUIET);
        let before = given_back();
        cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
        let second = Duration::from_secs(1);
        let graphics = [
            graphics_given_back_after(cx, MINIMISED - second),
            graphics_given_back_after(cx, second),
        ];
        let heap = given_back_after(cx, QUIET) - before;
        let later = graphics_given_back_after(cx, 10 * REST);
        cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
        cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
        let again = graphics_given_back_after(cx, MINIMISED);
        assert_eq!((graphics, heap, later, again), ([0, 1], 1, 1, 2));
    }

    #[gpui_kit::test]
    fn minimising_and_restoring_quickly_gives_nothing_back(cx: &mut TestAppContext) {
        let (_directory, _mail, _account) = in_tray(cx);
        let window = open_window(cx);
        given_back_after(cx, 2 * QUIET);
        for _ in 0..5 {
            cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
            given_back_after(cx, MINIMISED - Duration::from_secs(1));
            cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
            given_back_after(cx, Duration::from_millis(100));
        }
        assert_eq!(graphics_given_back_after(cx, 2 * MINIMISED), 0);
    }

    #[gpui_kit::test]
    fn a_minimised_window_waits_for_a_sync_a_send_and_an_import(cx: &mut TestAppContext) {
        let (_directory, mail, account) = in_tray(cx);
        let window = open_window(cx);
        given_back_after(cx, 2 * QUIET);
        let minimised = |cx: &mut TestAppContext| {
            cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
            graphics_given_back_after(cx, 3 * MINIMISED)
        };
        let ended = |cx: &mut TestAppContext| {
            let given = graphics_given_back_after(cx, 3 * QUIET);
            cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
            given_back_after(cx, 2 * QUIET);
            given
        };
        let report = |cx: &mut TestAppContext, event| {
            mail.update(cx, |mail, cx| mail.report_sync(account, event, cx));
        };
        let importing = mail.read_with(cx, |mail, _| mail.importing());
        let during_import = minimised(cx);
        drop(importing);
        let imported = ended(cx);
        let done = SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done: 1,
            total: 2,
        };
        report(cx, done);
        let during_sync = minimised(cx);
        report(cx, SyncEvent::Watching);
        let synced = ended(cx);

        cx.executor().allow_parking();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        mail.update(cx, |mail, _| mail.sync_with(&server));
        report(cx, SyncEvent::Watching);
        let address = |email: &str| engine::Address {
            name: None,
            email: email.into(),
        };
        let draft = engine::LocalDraft {
            to: vec![address("grace@example.org")],
            ..engine::LocalDraft::new(1, account, address("ada@example.org"))
        };
        mail.update(cx, |mail, cx| mail.send(draft, cx)).unwrap();
        let during_send = minimised(cx);
        mail.update(cx, |mail, cx| {
            mail.sent_or_not(account, 1, mail_service::Sending::Sent, cx);
        });
        let sent = ended(cx);
        assert_eq!(
            [during_import, imported, during_sync, synced, during_send, sent],
            [0, 1, 1, 2, 2, 3]
        );
    }

    #[test]
    fn only_the_programs_unchanged_read_only_mappings_are_picked() {
        let mapping = |range: &str, permissions: &str, inode: u32, anonymous: u32, swap: u32| {
            format!(
                "{range} {permissions} 00000000 08:02 {inode} /usr/bin/merle (deleted)\n\
                 Size:  4 kB\nAnonymous:  {anonymous} kB\nSwap:  {swap} kB\nVmFlags: rd mr\n"
            )
        };
        let smaps = [
            mapping("1000-2000", "r--p", 7, 0, 0),
            mapping("2000-5000", "r-xp", 7, 0, 0),
            // Relocated when the program was loaded, then made read-only; in memory or in swap.
            mapping("5000-6000", "r--p", 7, 4, 0),
            mapping("6000-7000", "r--p", 7, 0, 4),
            mapping("7000-8000", "rw-p", 7, 0, 0),
            mapping("8000-9000", "r--s", 7, 0, 0),
            mapping("9000-a000", "---p", 7, 0, 0),
            mapping("a000-b000", "r-xp", 8, 0, 0),
            mapping("b000-c000", "r--p", 0, 0, 0),
        ]
        .concat();
        assert_eq!(
            unchanged_code(&smaps, 0x2004),
            vec![0x1000..0x2000, 0x2000..0x5000]
        );
        assert!(unchanged_code(&smaps, 0xb004).is_empty(), "no file");
        assert!(unchanged_code(&smaps, 0xf000).is_empty(), "no mapping");
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn the_programs_own_code_is_handed_back_and_read_again() {
        // A table of pointers: relocated at load, so dropping its pages would break it.
        static NAMES: [&str; 2] = ["code", "data"];
        let dropped = give_code_back();
        assert!(dropped > 0);
        assert_eq!(std::hint::black_box(&NAMES).join(" "), "code data");
    }
}
