//! Parts of startup that draw nothing: single instance, daemon and tray start.

use resonance_ipc::singleton::{self, InstanceGuard};
use resonance_ipc::tray::{TrayConfig, control};
use resonance_ipc::{paths, service as daemon_service, transport};

use super::service;
use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_AUTOSTART_ENV: &str = "RESONANCE_NO_AUTOSTART";
const DEMO_ENV: &str = "RESONANCE_DEMO";
const SPAWN_WAIT: Duration = Duration::from_secs(2);

pub(crate) enum Instance {
    /// Keep the guard alive for as long as the program runs.
    Only(InstanceGuard),
    /// Another GUI is running and was asked to show its window: exit.
    AlreadyRunning,
    /// The check itself failed; start anyway.
    Unchecked(io::Error),
}

pub(crate) fn acquire_instance() -> Instance {
    acquire_named(control::GUI_INSTANCE)
}

fn acquire_named(name: &str) -> Instance {
    match singleton::acquire(name) {
        Ok(Some(guard)) => Instance::Only(guard),
        Ok(None) => {
            if let Err(e) = singleton::request_raise(name) {
                eprintln!("GUI: could not raise the running window: {e}");
            }
            Instance::AlreadyRunning
        }
        Err(e) => Instance::Unchecked(e),
    }
}

/// True once per request from a second launch or the tray. Poll from a UI timer.
pub(crate) fn take_raise() -> bool {
    singleton::take_raise(control::GUI_INSTANCE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunMode {
    Normal,
    /// Connect to a daemon if there is one, but start nothing.
    NoAutostart,
    /// Sample data, no daemon, nothing started.
    Demo,
}

impl RunMode {
    pub(crate) fn from_env() -> Self {
        Self::from_vars(
            std::env::var_os(DEMO_ENV).as_deref(),
            std::env::var_os(NO_AUTOSTART_ENV).as_deref(),
        )
    }

    const fn from_vars(demo: Option<&OsStr>, no_autostart: Option<&OsStr>) -> Self {
        match (demo, no_autostart) {
            (Some(_), _) => Self::Demo,
            (None, Some(_)) => Self::NoAutostart,
            (None, None) => Self::Normal,
        }
    }
}

/// Why the daemon did not come up at startup.
#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error("{} was started but does not answer (its log: {})", daemon.display(), log.display())]
    NoAnswer { daemon: PathBuf, log: PathBuf },
    #[error("the service of the sound engine was started but the engine does not answer")]
    ServiceSilent,
    #[error("could not run {}", daemon.display())]
    Spawn {
        daemon: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl From<StartError> for io::Error {
    fn from(error: StartError) -> Self {
        Self::other(error)
    }
}

/// Start the daemon and the tray as needed, on a thread of its own. `on_daemon` hears
/// how the daemon start went; it is not called when the mode starts nothing.
pub(crate) fn start_background(
    mode: RunMode,
    on_daemon: impl FnOnce(io::Result<()>) + Send + 'static,
) -> io::Result<()> {
    match mode {
        RunMode::NoAutostart | RunMode::Demo => Ok(()),
        RunMode::Normal => std::thread::Builder::new()
            .name("resonance-daemon-spawner".into())
            .spawn(|| {
                on_daemon(start_daemon());
                start_tray();
            })
            .map(drop),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonStart {
    AlreadyRunning,
    ServiceManager,
    Direct,
}

impl DaemonStart {
    fn decide(reachable: bool, manager: impl FnOnce() -> bool) -> Self {
        if reachable {
            Self::AlreadyRunning
        } else if manager() {
            Self::ServiceManager
        } else {
            Self::Direct
        }
    }
}

fn start_daemon() -> io::Result<()> {
    match DaemonStart::decide(transport::is_reachable(), daemon_service::manager_available) {
        DaemonStart::AlreadyRunning => Ok(()),
        // No direct spawn after a successful start: it would take the pidfile and
        // lock the service manager's own daemon out.
        DaemonStart::ServiceManager => match daemon_service::start() {
            Ok(()) if transport::is_reachable() => Ok(()),
            Ok(()) => Err(StartError::ServiceSilent.into()),
            Err(e) => {
                eprintln!("GUI: service manager start failed ({e}); falling back to direct spawn");
                spawn_daemon()
            }
        },
        DaemonStart::Direct => spawn_daemon(),
    }
}

fn start_tray() {
    if TrayConfig::load().start_tray_with_gui
        && let Err(e) = service::start_tray()
    {
        eprintln!("GUI: could not start the tray: {e}");
    }
}

fn spawn_daemon() -> io::Result<()> {
    let daemon = daemon_service::daemon_bin();
    let log_path = paths::daemon_log_path();
    eprintln!(
        "GUI: spawning {} (logs → {})",
        daemon.display(),
        log_path.display()
    );
    let mut cmd = Command::new(&daemon);
    if std::env::var_os("RUST_LOG").is_none() {
        cmd.env("RUST_LOG", "info");
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .and_then(|out| Ok((out.try_clone()?, out)));
    match log {
        Ok((out, err)) => {
            cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        }
        Err(e) => eprintln!("GUI: no daemon log at {}: {e}", log_path.display()),
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(source) => return Err(StartError::Spawn { daemon, source }.into()),
    };
    let answers = wait_for_daemon(SPAWN_WAIT);
    // Without a service manager the GUI must reap it.
    let reaper = std::thread::Builder::new()
        .name("resonance-daemon-reaper".into())
        .spawn(move || child.wait().map(drop));
    if let Err(e) = reaper {
        eprintln!("GUI: could not watch the daemon process: {e}");
    }
    if answers {
        Ok(())
    } else {
        // It may only be slow: the GUI keeps trying, and forgets this once it answers.
        Err(StartError::NoAnswer {
            daemon,
            log: log_path,
        }
        .into())
    }
}

fn wait_for_daemon(timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if transport::is_reachable() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_starts_in_demo_or_no_autostart_mode() {
        let set = Some(OsStr::new("1"));
        assert_eq!(RunMode::from_vars(None, None), RunMode::Normal);
        assert_eq!(RunMode::from_vars(None, set), RunMode::NoAutostart);
        assert_eq!(RunMode::from_vars(set, set), RunMode::Demo);
    }

    #[test]
    fn a_running_daemon_is_left_alone_and_the_manager_is_preferred() {
        assert_eq!(
            DaemonStart::decide(true, || panic!("must not probe the manager")),
            DaemonStart::AlreadyRunning
        );
        assert_eq!(
            DaemonStart::decide(false, || true),
            DaemonStart::ServiceManager
        );
        assert_eq!(DaemonStart::decide(false, || false), DaemonStart::Direct);
    }

    #[test]
    fn a_second_instance_asks_the_first_to_show_itself() {
        let name = format!("resonance-gui-test-{}", std::process::id());
        let first = acquire_named(&name);
        assert!(matches!(first, Instance::Only(_)));
        assert!(matches!(acquire_named(&name), Instance::AlreadyRunning));
        assert!(singleton::take_raise(&name));
        assert!(!singleton::take_raise(&name));
        drop(first);
        let lock = paths::runtime_dir().join(format!("{name}.lock"));
        #[expect(
            clippy::let_underscore_must_use,
            reason = "clean-up only, and the lock file only exists on Unix"
        )]
        let _ = std::fs::remove_file(lock);
    }
}
