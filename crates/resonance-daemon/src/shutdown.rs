//! Process lifecycle: single-instance pidfile, runtime paths, and cleanup of
//! the socket + pidfile on exit (graceful, signalled, or `Shutdown` command).

use std::path::PathBuf;

/// Unix socket path. Re-exported from `resonance_ipc::paths` so daemon and
/// every client agree on the location.
#[cfg(unix)]
pub(crate) fn socket_path() -> PathBuf {
    resonance_ipc::paths::default_socket_path()
}

/// `<runtime_dir>/resonanced.pid` — records the live daemon's PID (for humans
/// and `ps`). The authoritative single-instance guard is the lock file below;
/// this is informational only.
pub(crate) fn pidfile_path() -> PathBuf {
    resonance_ipc::paths::runtime_dir().join("resonanced.pid")
}

/// `<runtime_dir>/resonanced.lock` — the single-instance lock. Held for the
/// whole process lifetime via an exclusive advisory lock (`flock`) so the
/// kernel releases it automatically on exit/crash — no stale-PID reclaim race.
pub(crate) fn lockfile_path() -> PathBuf {
    resonance_ipc::paths::runtime_dir().join("resonanced.lock")
}

/// Outcome of trying to become the single live daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Singleton {
    /// We hold the lock — proceed to bind the socket and run.
    Acquired,
    /// Another live daemon already holds it — the caller should exit cleanly.
    AlreadyRunning,
}

// Hold the locked fd open for the entire process lifetime: dropping the `File`
// closes the fd, which releases the `flock`. Stashing it here keeps the lock
// alive without threading the handle through `main`.
#[cfg(unix)]
static LOCK_FILE: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

/// Remove the IPC endpoint (Unix socket / Windows port file) and the pidfile.
/// Idempotent; missing files are ignored.
#[expect(
    clippy::let_underscore_must_use,
    reason = "missing files are fine, and a leftover one does not block the next start"
)]
pub(crate) fn cleanup() {
    crate::session::flush();
    #[cfg(unix)]
    let _ = std::fs::remove_file(socket_path());
    #[cfg(windows)]
    let _ = std::fs::remove_file(resonance_ipc::paths::port_file_path());
    let _ = std::fs::remove_file(pidfile_path());
}

/// Try to become the single live daemon.
///
/// Unix: take an exclusive, non-blocking advisory lock (`flock`) on the lock
/// file and hold it for the process lifetime. If another daemon already holds
/// it we return `AlreadyRunning` so the caller can exit *cleanly* (exit 0) —
/// crucially NOT an error, so launchd's `KeepAlive { SuccessfulExit = false }`
/// does not treat a duplicate-launch race as a crash and relaunch it in a loop.
/// The kernel drops the lock when the fd closes (process exit/crash), so there
/// is no stale-PID reclaim race: a dead daemon's lock is simply gone.
///
/// Windows has no `flock`; fall back to the PID-file liveness check there (the
/// Windows daemon is the APO control plane, not a racy audio path).
#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "std has no flock before Rust 1.89 (File::try_lock)"
)]
pub(crate) fn acquire_singleton() -> std::io::Result<Singleton> {
    use std::os::unix::io::AsRawFd;
    let path = lockfile_path();
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)?;
    // SAFETY: `file` owns the open fd and outlives the call; `LOCK_NB` makes it fail fast with
    // `EWOULDBLOCK` instead of blocking when another daemon holds the lock.
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::EWOULDBLOCK) => Ok(Singleton::AlreadyRunning),
            _ => Err(err),
        };
    }
    // We own it. Record our PID (best-effort, informational) and keep the locked
    // fd alive for the whole process lifetime.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the lock file is the guard; the pidfile is informational"
    )]
    let _ = std::fs::write(pidfile_path(), std::process::id().to_string());
    #[expect(
        clippy::let_underscore_must_use,
        reason = "only the process that wins the lock gets here, and it does so once"
    )]
    let _ = LOCK_FILE.set(file);
    Ok(Singleton::Acquired)
}

#[cfg(windows)]
pub(crate) fn acquire_singleton() -> std::io::Result<Singleton> {
    let path = pidfile_path();
    if let Ok(contents) = std::fs::read_to_string(&path) {
        if let Ok(pid) = contents.trim().parse::<u32>() {
            if pid != std::process::id() && process_alive(pid) {
                return Ok(Singleton::AlreadyRunning);
            }
        }
    }
    std::fs::write(&path, std::process::id().to_string())?;
    Ok(Singleton::Acquired)
}

/// Whether a process with this PID currently exists.
///
/// Unix: `kill(pid, 0)` — returns 0 if the signal could be sent (process is
/// alive), `ESRCH` if no such process, `EPERM` if it exists but we can't signal
/// it (still alive). Avoids the Linux-specific `/proc` probe.
///
/// Unix no longer uses this at runtime (the lock file is the single-instance
/// guard); it is retained for the cross-platform liveness tests.
#[cfg(all(unix, test))]
#[expect(unsafe_code, reason = "libc::kill with signal 0 is the liveness probe")]
fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: `kill(pid, 0)` performs no signal delivery; it only checks
    // whether `pid` denotes a process the caller could signal. Pure syscall.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    errno == libc::EPERM
}

/// Windows: open the process with the minimal query right. A valid handle means
/// the PID is live; closing it immediately is required to avoid a handle leak.
/// A reaped/never-existed PID yields a null handle.
#[cfg(windows)]
#[expect(unsafe_code, reason = "the process liveness query is Win32 FFI")]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // A still-running process reports exit code STILL_ACTIVE (259).
    const STILL_ACTIVE: u32 = 259;
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess returns null on failure (no such process / access
    // denied). On success we own the handle and close it exactly once, and
    // `code` outlives the call that writes to it.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        // OpenProcess STILL SUCCEEDS on a process that has been terminated but not
        // yet reaped — so it can't distinguish "running" from "exiting". Without
        // this check, restarting the daemon (taskkill old → spawn new) had the new
        // instance see the dying old PID as alive and bail on the single-instance
        // guard. Treat anything not STILL_ACTIVE as dead.
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &raw mut code) != 0;
        CloseHandle(handle);
        ok && code == STILL_ACTIVE
    }
}

/// Install termination handlers that clean up the IPC endpoint + pidfile and
/// exit. Unix listens for SIGINT/SIGTERM; Windows for Ctrl-C / Ctrl-Break.
/// Either path publishes an APO bypass first: a signalled daemon must not
/// leave the in-graph APO applying a chain whose control plane is gone.
pub(crate) fn install_signal_handlers(shared: &crate::state::SharedState) {
    #[cfg(unix)]
    {
        let shared = shared.clone();
        tokio::spawn(async move {
            use tokio::signal::unix::{SignalKind, signal};
            let mut term = match signal(SignalKind::terminate()) {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("SIGTERM handler: {e}");
                    return;
                }
            };
            let mut int = match signal(SignalKind::interrupt()) {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("SIGINT handler: {e}");
                    return;
                }
            };
            tokio::select! {
                _ = term.recv() => tracing::info!("SIGTERM received"),
                _ = int.recv() => tracing::info!("SIGINT received"),
            }
            shared.publish_apo_bypass();
            cleanup();
            std::process::exit(0);
        });
    }

    #[cfg(windows)]
    {
        let shared = shared.clone();
        tokio::spawn(async move {
            if let Err(e) = tokio::signal::ctrl_c().await {
                tracing::warn!("Ctrl-C handler: {e}");
                return;
            }
            tracing::info!("Ctrl-C received");
            shared.publish_apo_bypass();
            cleanup();
            std::process::exit(0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive() {
        assert!(process_alive(std::process::id()));
    }

    #[test]
    fn pid_zero_is_not_alive() {
        // PID 0 is reserved (kernel scheduler) — kill(0, …) targets the
        // whole process group, not pid 0 the process. Treat it as "not
        // alive" so a corrupted/empty pidfile doesn't wedge startup.
        assert!(!process_alive(0));
    }

    #[test]
    fn improbable_pid_is_not_alive() {
        // PID_MAX_LIMIT is 2^22 on Linux; macOS hands out far smaller pids.
        // Either way this value will not be in use.
        assert!(!process_alive(4_194_305));
    }

    #[cfg(unix)]
    #[test]
    fn pid_1_is_alive_on_unix() {
        // pid 1 is the init/launchd process on every Unix — always running.
        // We use this instead of a `fork()`-based test to keep tests pure.
        // On macOS we may get EPERM (process exists, caller can't signal it)
        // — `process_alive` treats that as "alive", which is correct.
        assert!(process_alive(1));
    }
}
