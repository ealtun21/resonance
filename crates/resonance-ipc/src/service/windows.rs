//! Windows backend: per-user autostart via the `HKCU\…\Run` registry key.
//!
//! A Windows *Service* (SCM) runs in session 0, which has no audio endpoints,
//! and a Task Scheduler task can't be created from a non-elevated process
//! ("Access is denied"). The per-user Run key needs no elevation and starts the
//! daemon at logon in the interactive session (where WASAPI endpoints live) —
//! the practical equivalent of the systemd/launchd *user* service.
//!
//! Mapping to the cross-platform `service` API:
//!   - install   → nothing to do (no unit file; autostart is the Run key).
//!   - enable    → add the Run key (autostart at logon) and start now.
//!   - disable   → remove the Run key and stop the daemon.
//!   - start/stop/restart → spawn / kill `resonanced.exe`.
//!   - `is_installed` → the daemon binary is resolvable (it's what the installer ships).
//!   - `is_active`  → a `resonanced.exe` process is running.
//!   - `is_enabled` → the Run key value is present and not switched off under Startup apps.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_registry::CURRENT_USER;

/// `Command` for a console program (`taskkill`) that does NOT pop a console
/// window. The GUI/daemon are `#![windows_subsystem = "windows"]`, so a
/// console-subsystem child with no creation flags makes Windows allocate a fresh
/// console window that flashes open/closed.
///
/// `pub(crate)` so `singleton`'s `taskkill` can reuse it instead of duplicating
/// the flag.
pub(crate) fn hidden(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Take this process's own standard handles out of what a child inherits. `Stdio::null()` gives
/// a child null handles of its own, but Windows still hands it every inheritable handle of the
/// launcher, and a redirected output (`resonance daemon start > log`) is one: the file stayed
/// locked, and a capturing caller waited, for as long as the detached child lived.
// shortcut: only the standard handles, so an inheritable handle the launcher got from its own
// parent (the log of a script that calls it) still reaches the child; use
// `CommandExt::inherit_handles(false)` once it is stable (rust-lang/rust#146407).
#[expect(unsafe_code, reason = "the inherit flag of a handle is Win32 FFI")]
pub(crate) fn keep_std_handles() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    for handle in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        // SAFETY: the call only changes a flag of a handle this process owns; for a missing
        // standard handle (null, in a program without a console) it fails and changes nothing.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

pub(crate) const UNIT_NAME: &str = "Resonance";

pub(crate) const UNAVAILABLE_MESSAGE: &str =
    "the autostart registry is not writable — start the daemon by running resonanced.exe";

/// The `HKCU` key whose values Windows runs at logon.
pub(crate) const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The daemon's autostart: the same value the installer's autostart task writes.
const AUTOSTART: UserValue = UserValue {
    key: RUN_KEY,
    name: "Resonance",
};

/// Where Windows keeps the on/off switch of each Run value (Settings → Apps →
/// Startup, and the Startup tab of Task Manager).
const STARTUP_APPROVED: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// One string value under an `HKCU` key (a logon command in the Run key), read
/// and written in-process. The status polls ask for it every few seconds: a
/// `reg.exe` child per question is slow, and a program that keeps spawning it
/// on the Run key looks like malware to a heuristic scanner.
pub(crate) struct UserValue {
    pub(crate) key: &'static str,
    pub(crate) name: &'static str,
}

impl UserValue {
    /// `HKCU\<key>\<name>`, for display only.
    pub(crate) fn display_path(&self) -> PathBuf {
        PathBuf::from(format!(r"HKCU\{}\{}", self.key, self.name))
    }

    /// Whether the value exists, whatever its type and data. A missing key, a
    /// missing value and a key that cannot be opened all read as "not there".
    pub(crate) fn exists(&self) -> bool {
        CURRENT_USER
            .open(self.key)
            .and_then(|key| key.get_type(self.name))
            .is_ok()
    }

    /// Whether Windows runs it at logon: the value exists and the user has not
    /// switched it off under Startup apps (Windows marks "off" with an odd
    /// first byte in its own value there; no value means "on").
    pub(crate) fn runs_at_logon(&self) -> bool {
        self.exists()
            && !CURRENT_USER
                .open(STARTUP_APPROVED)
                .and_then(|key| key.get_value(self.name))
                .is_ok_and(|switch| switch.first().is_some_and(|flag| flag % 2 == 1))
    }

    /// Write `data` as `REG_SZ`, creating the key when it is missing and
    /// replacing a value of any other type. Also takes back an "off" under
    /// Startup apps: switching autostart on here has to mean it starts.
    pub(crate) fn set(&self, data: &str) -> io::Result<()> {
        CURRENT_USER.create(self.key)?.set_string(self.name, data)?;
        if let Ok(switches) = CURRENT_USER.options().write().open(STARTUP_APPROVED) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "best effort: there is no switch to delete unless the user turned it off"
            )]
            let _ = switches.remove_value(self.name);
        }
        Ok(())
    }

    /// Delete the value. Fails when the key or the value is missing.
    pub(crate) fn remove(&self) -> io::Result<()> {
        CURRENT_USER
            .options()
            .write()
            .open(self.key)?
            .remove_value(self.name)?;
        Ok(())
    }
}

/// A Run command for `exe`. Quoted: an unquoted path with a space in it
/// ("C:\Program Files\…") is ambiguous at logon. Matches what the installer writes.
pub(crate) fn run_command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// Informational only (Windows has no unit file — autostart lives in the
/// HKCU Run key). Returned for display/parity with the other backends.
pub(crate) fn unit_path() -> PathBuf {
    AUTOSTART.display_path()
}

/// The Run key is always available (no manager to probe).
pub(crate) const fn manager_available() -> bool {
    true
}

/// No unit file to write: the daemon binary is the install (shipped by the
/// installer), and autostart is a separate `enable` (the Run key).
pub(crate) fn is_installed() -> bool {
    super::daemon_bin().is_file()
}

/// The daemon is up if it's accepting IPC connections. Uses the loopback
/// liveness probe (no subprocess) rather than `tasklist` — accurate (a bound
/// port is what actually matters) and never pops a console window.
pub(crate) fn is_active() -> bool {
    crate::transport::is_reachable()
}

/// Enabled = the Run key value exists and Startup apps has not switched it off.
pub(crate) fn is_enabled() -> bool {
    AUTOSTART.runs_at_logon()
}

/// Nothing to install: there is no unit file, and the daemon binary is placed
/// by the installer. Autostart is configured separately via `enable`.
#[expect(
    clippy::unnecessary_wraps,
    reason = "Result for parity with the Linux/macOS service API, where install can fail"
)]
pub(crate) const fn install() -> io::Result<()> {
    Ok(())
}

pub(crate) fn uninstall() -> io::Result<()> {
    disable()
}

/// Spawn the daemon detached (no console window, survives the launching process).
fn spawn_daemon() -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Null the daemon's stdio. Otherwise the detached child inherits the
    // launcher's stdout/stderr handles: a piped CLI (`resonance daemon restart`)
    // then blocks until the daemon exits (the pipe stays open), and the daemon's
    // own stderr (e.g. a startup bail) leaks back onto the launcher's output.
    keep_std_handles();
    Command::new(super::daemon_bin())
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

pub(crate) fn start() -> io::Result<()> {
    // Idempotent: if the daemon already answers IPC, don't spawn a second
    // `resonanced.exe` that would just bail on the pidfile guard (a momentary
    // ghost process, and on a locked-down box an unnecessary launch that can
    // trip security/AV prompts). The pidfile guard still backstops a race.
    if is_active() {
        return Ok(());
    }
    spawn_daemon()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "Result for parity with the Linux/macOS service API, where stop can fail"
)]
pub(crate) fn stop() -> io::Result<()> {
    // Graceful first: over IPC the daemon publishes an APO bypass before
    // exiting, so audio stops being processed the moment it dies. A bare
    // taskkill (the fallback) skips that hook — the APO's heartbeat
    // staleness then bypasses within ~2 s instead.
    if let Ok(mut c) =
        crate::transport::SyncClient::connect_with_timeout(std::time::Duration::from_millis(400))
    {
        if c.send(crate::Command::Shutdown).is_ok() {
            for _ in 0..33 {
                if !is_active() {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
        }
    }
    // `/t` kills the process tree; taskkill blocks until termination is
    // initiated. A new daemon spawned right after still reclaims the pidfile:
    // the daemon's single-instance check treats a terminating PID as dead
    // (GetExitCodeProcess != STILL_ACTIVE), so no exit-poll is needed here.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "best effort: taskkill fails when the daemon is already gone, which is the goal"
    )]
    let _ = hidden("taskkill")
        .args(["/im", "resonanced.exe", "/t", "/f"])
        .output();
    Ok(())
}

pub(crate) fn restart() -> io::Result<()> {
    stop()?;
    // `taskkill` returns once termination is *initiated*, before the OS reaps the
    // PID. If we spawn immediately, the new daemon's single-instance pidfile
    // guard can still see the old PID mid-exit and bail, leaving nothing running.
    // Wait for the old instance to actually stop accepting IPC, bounded so a
    // wedged process can't hang `daemon restart` (commit 4c277ac dropped the old
    // ~2.5s tasklist poll for being slow — this is the minimal fast equivalent
    // using the no-subprocess loopback probe, capped at ~500ms / ~15ms steps).
    for _ in 0..33 {
        if !is_active() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    start()
}

pub(crate) fn enable() -> io::Result<()> {
    AUTOSTART.set(&run_command(&super::daemon_bin()))?;
    // `enable` must leave the daemon running now (matches systemd `enable --now`
    // / xdg `enable`), not merely set the Run key for next logon. Propagate a
    // spawn failure so the UI sees a real error instead of a silent no-op.
    if !is_active() {
        start()?;
    }
    Ok(())
}

pub(crate) fn disable() -> io::Result<()> {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "best effort: deleting a missing Run value fails, and it is then already disabled"
    )]
    let _ = AUTOSTART.remove();
    stop()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_registry::Type;

    /// A value in a key of the test's own, so nothing here touches the real Run key.
    fn scratch(key: &'static str) -> UserValue {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only clears what an aborted earlier run left behind"
        )]
        let _ = CURRENT_USER.remove_tree(key);
        UserValue { key, name: "Demo" }
    }

    #[test]
    fn a_missing_key_or_value_reads_as_absent_and_cannot_be_removed() {
        let value = scratch(r"Software\ResonanceTest-absent");
        assert!(!value.exists(), "missing key");
        assert!(value.remove().is_err(), "missing key");

        let key = CURRENT_USER.create(value.key).unwrap();
        key.set_string("Other", "x").unwrap();
        assert!(!value.exists(), "missing value");
        assert!(value.remove().is_err(), "missing value");

        CURRENT_USER.remove_tree(value.key).unwrap();
    }

    #[test]
    fn set_creates_the_key_and_writes_the_command_as_a_string() {
        let value = scratch(r"Software\ResonanceTest-set");
        let command = run_command(Path::new(r"C:\Program Files\Resonance\resonanced.exe"));
        assert_eq!(command, r#""C:\Program Files\Resonance\resonanced.exe""#);

        value.set(&command).unwrap();
        assert!(value.exists());
        let key = CURRENT_USER.open(value.key).unwrap();
        assert_eq!(key.get_type(value.name).unwrap(), Type::String);
        assert_eq!(key.get_string(value.name).unwrap(), command);

        value.remove().unwrap();
        assert!(!value.exists());
        assert!(key.get_type(value.name).is_err());

        CURRENT_USER.remove_tree(value.key).unwrap();
    }

    #[test]
    fn a_value_of_any_type_counts_and_set_replaces_it_with_a_string() {
        let value = scratch(r"Software\ResonanceTest-type");
        let key = CURRENT_USER.create(value.key).unwrap();
        key.set_u32(value.name, 7).unwrap();
        assert!(value.exists(), "any type is \"enabled\"");

        value.set("plain").unwrap();
        assert_eq!(key.get_type(value.name).unwrap(), Type::String);
        assert_eq!(key.get_string(value.name).unwrap(), "plain");

        CURRENT_USER.remove_tree(value.key).unwrap();
    }

    #[test]
    fn display_path_names_the_run_value() {
        assert_eq!(
            unit_path(),
            PathBuf::from(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Resonance")
        );
    }
}
