//! What the server says and what it never does (docs/SECURITY-SERVER.md, SEC-2 to SEC-4).

/// Logs to stderr, by default from `info` up. A panic is logged by its place only, as its message could
/// show mail, and then ends the process for the service manager to start again: a worker that is gone would
/// leave its account unsynced. A panic while a request of an agent is answered ends that request alone.
pub(crate) fn start() {
    mail_service::diagnostics::log_to_stderr();
    std::panic::set_hook(Box::new(|panic| {
        match panic.location() {
            Some(place) => log::error!("crashed at {place}"),
            None => log::error!("crashed"),
        }
        if !crate::mcp::answers_agents() {
            std::process::abort();
        }
    }));
}

/// Keeps the process out of core files, and its memory from other processes of its user.
pub(crate) fn hide_from_crash_dumps() {
    #[cfg(target_os = "linux")]
    if let Err(error) = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
    {
        log::warn!("a crash could write secrets to a core file: {error}");
    }
}
