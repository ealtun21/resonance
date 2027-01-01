//! Worker thread for the daemon service and the tray, whose calls can take seconds.

use super::event::AppEvent;
use super::profiles::with_causes;
use super::worker::Flushed;
use async_channel::Sender;
use resonance_ipc::service;
use resonance_ipc::tray::{TrayConfig, autostart, control};
use std::io;
use std::process::{Child, ExitStatus};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Every poll starts several `systemctl` processes.
const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// A tray that cannot run is gone within this time.
const TRAY_START_WAIT: Duration = Duration::from_secs(1);
const TRAY_STOP_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceAction {
    Start,
    Stop,
    Restart,
    /// Also starts the daemon.
    EnableAutostart,
    /// Also stops the daemon.
    DisableAutostart,
    StartTray,
    StopTray,
    EnableTrayAutostart,
    DisableTrayAutostart,
}

impl ServiceAction {
    pub(crate) const fn done_text(self) -> &'static str {
        match self {
            Self::Start => "Sound engine started",
            Self::Stop => "Sound engine stopped",
            Self::Restart => "Sound engine restarted",
            Self::EnableAutostart => "Sound engine starts at login",
            Self::DisableAutostart => "Sound engine no longer starts at login",
            Self::StartTray => "Tray started",
            Self::StopTray => "Tray stopped",
            Self::EnableTrayAutostart => "Tray starts at login",
            Self::DisableTrayAutostart => "Tray no longer starts at login",
        }
    }

    pub(crate) const fn failed_text(self) -> &'static str {
        match self {
            Self::Start => "Could not start the sound engine",
            Self::Stop => "Could not stop the sound engine",
            Self::Restart => "Could not restart the sound engine",
            Self::EnableAutostart | Self::DisableAutostart => {
                "Could not change the sound engine's autostart"
            }
            Self::StartTray => "The tray could not start",
            Self::StopTray => "Could not stop the tray",
            Self::EnableTrayAutostart | Self::DisableTrayAutostart => {
                "Could not change tray autostart"
            }
        }
    }

    /// Whether it is about the tray, not the daemon.
    pub(crate) const fn is_tray(self) -> bool {
        match self {
            Self::StartTray
            | Self::StopTray
            | Self::EnableTrayAutostart
            | Self::DisableTrayAutostart => true,
            Self::Start
            | Self::Stop
            | Self::Restart
            | Self::EnableAutostart
            | Self::DisableAutostart => false,
        }
    }
}

/// A daemon or tray action that did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServiceFailure {
    pub(crate) action: ServiceAction,
    /// Why, in plain words.
    reason: String,
    /// What the service manager said, if `reason` leaves that out.
    pub(crate) detail: Option<String>,
}

impl ServiceFailure {
    pub(super) fn of_action(action: ServiceAction, error: &io::Error) -> Self {
        let text = with_causes(error);
        // The daemon's actions pass on the output of `systemctl` or its like.
        let (reason, detail) = if action.is_tray() {
            (text, None)
        } else {
            let reason = "the system's service manager reported a problem";
            (reason.to_owned(), Some(text))
        };
        Self {
            action,
            reason,
            detail,
        }
    }

    /// The start the app makes at launch words its own errors.
    pub(super) fn at_launch(error: &io::Error) -> Self {
        Self {
            action: ServiceAction::Start,
            reason: with_causes(error),
            detail: None,
        }
    }

    /// One sentence for the user.
    pub(crate) fn text(&self) -> String {
        format!("{}: {}", self.action.failed_text(), self.reason)
    }

    /// With everything that is known, for the log.
    pub(super) fn full_text(&self) -> String {
        let why = self.detail.as_ref().unwrap_or(&self.reason);
        format!("{}: {why}", self.action.failed_text())
    }
}

/// Whether something on screen shows the status of the services.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Watch {
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServiceRequest {
    Run(ServiceAction),
    SaveTray(TrayConfig),
    Watch(Watch),
    /// Attach the equalizer to this Windows playback endpoint. Windows asks the user first.
    SetUpOutput(String),
    /// Everything queued before this has been dealt with.
    Flush(Flushed),
}

/// How the daemon's service can be controlled here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceManager {
    Available(service::Status),
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ServiceSnapshot {
    pub(crate) daemon: ServiceManager,
    pub(crate) tray: control::TrayStatus,
}

impl ServiceSnapshot {
    /// What demo mode shows: all of it runs, and no button does anything.
    pub(crate) const DEMO: Self = Self {
        daemon: ServiceManager::Available(service::Status {
            installed: true,
            active: true,
            enabled: true,
        }),
        tray: control::TrayStatus {
            running: true,
            autostart: false,
        },
    };
}

#[derive(Debug)]
pub(crate) enum ServiceEvent {
    Status(ServiceSnapshot),
    Finished {
        action: ServiceAction,
        result: io::Result<()>,
    },
    TraySaved(io::Result<()>),
    /// The start the app makes at launch is over.
    LaunchStarted(io::Result<()>),
    /// The user answered Windows' question about setting up an output: it runs now, or why
    /// it does not.
    OutputSetUp(io::Result<()>),
}

/// The system calls, separated so tests never touch the real service.
pub(crate) trait Backend {
    fn run(&mut self, action: ServiceAction) -> io::Result<()>;
    fn snapshot(&mut self) -> ServiceSnapshot;
    fn save_tray(&mut self, config: &TrayConfig) -> io::Result<()>;
    fn set_up_output(&mut self, endpoint: &str) -> io::Result<()>;
}

/// The endpoint of output `id` while it still has to be set up. On Windows a playback device
/// that was added after the install does not carry the equalizer, and attaching it takes
/// administrator rights, which the daemon does not have.
#[cfg(target_os = "windows")]
pub(crate) fn endpoint_to_set_up(id: &str) -> Option<String> {
    resonance_ipc::apo_attach::unattached_endpoint(id).map(str::to_owned)
}

/// Only Windows has outputs that need setting up.
#[cfg(not(target_os = "windows"))]
pub(crate) const fn endpoint_to_set_up(_id: &str) -> Option<String> {
    None
}

#[cfg(target_os = "windows")]
use resonance_ipc::apo_attach::attach_elevated as set_up_endpoint;

#[cfg(not(target_os = "windows"))]
fn set_up_endpoint(_endpoint: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[derive(Debug, thiserror::Error)]
enum TrayError {
    #[error("it closed again right after it was started")]
    Closed,
    #[error("it does not react")]
    KeepsRunning,
}

/// Start the tray unless it runs, and see whether it stays.
pub(super) fn start_tray() -> io::Result<()> {
    match control::spawn()? {
        // Closing is fine when another one was faster.
        Some(tray) => match closed_within(tray, TRAY_START_WAIT)? {
            Some(status) if !control::is_running() => {
                eprintln!("GUI: the tray closed right after its start ({status})");
                Err(io::Error::other(TrayError::Closed))
            }
            Some(_) | None => Ok(()),
        },
        None => Ok(()),
    }
}

/// How `child` ended, if it did within `wait`. It is collected whenever it ends: until then
/// its process id would look alive.
fn closed_within(mut child: Child, wait: Duration) -> io::Result<Option<ExitStatus>> {
    let (ended, end) = mpsc::channel();
    std::thread::Builder::new()
        .name("resonance-tray-reaper".into())
        .spawn(move || {
            // Nobody listens any more once the start counted as good.
            let _late = ended.send(child.wait());
        })?;
    end.recv_timeout(wait).ok().transpose()
}

fn stop_tray() -> io::Result<()> {
    control::stop()?;
    let asked = Instant::now();
    while control::is_running() {
        if asked.elapsed() >= TRAY_STOP_WAIT {
            return Err(io::Error::other(TrayError::KeepsRunning));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

struct System;

impl Backend for System {
    fn run(&mut self, action: ServiceAction) -> io::Result<()> {
        match action {
            ServiceAction::Start => service::start(),
            ServiceAction::Stop => service::stop(),
            ServiceAction::Restart => service::restart(),
            ServiceAction::EnableAutostart => service::enable(),
            ServiceAction::DisableAutostart => service::disable(),
            ServiceAction::StartTray => start_tray(),
            ServiceAction::StopTray => stop_tray(),
            ServiceAction::EnableTrayAutostart => autostart::enable(),
            ServiceAction::DisableTrayAutostart => autostart::disable(),
        }
    }

    fn snapshot(&mut self) -> ServiceSnapshot {
        ServiceSnapshot {
            daemon: if service::manager_available() {
                ServiceManager::Available(service::status())
            } else {
                ServiceManager::Missing
            },
            tray: control::status(),
        }
    }

    fn save_tray(&mut self, config: &TrayConfig) -> io::Result<()> {
        config.save()
    }

    fn set_up_output(&mut self, endpoint: &str) -> io::Result<()> {
        set_up_endpoint(endpoint)
    }
}

pub(crate) fn spawn(
    requests: Receiver<ServiceRequest>,
    events: Sender<AppEvent>,
) -> io::Result<()> {
    std::thread::Builder::new()
        .name("resonance-service".into())
        .spawn(move || run(System, &requests, &events, POLL_INTERVAL))
        .map(drop)
}

fn run(
    mut backend: impl Backend,
    requests: &Receiver<ServiceRequest>,
    events: &Sender<AppEvent>,
    poll: Duration,
) {
    let mut last = None;
    let mut watch = Watch::Off;
    let mut look = true;
    loop {
        if std::mem::take(&mut look) {
            let snapshot = backend.snapshot();
            if last != Some(snapshot) {
                last = Some(snapshot);
                if emit(events, ServiceEvent::Status(snapshot)).is_err() {
                    return;
                }
            }
        }
        let request = match watch {
            Watch::On => requests.recv_timeout(poll),
            Watch::Off => requests.recv().map_err(RecvTimeoutError::from),
        };
        let event = match request {
            Ok(ServiceRequest::Run(action)) => {
                look = true;
                Some(ServiceEvent::Finished {
                    action,
                    result: backend.run(action),
                })
            }
            Ok(ServiceRequest::Watch(wanted)) => {
                watch = wanted;
                look = wanted == Watch::On;
                None
            }
            Ok(ServiceRequest::SaveTray(config)) => {
                Some(ServiceEvent::TraySaved(backend.save_tray(&config)))
            }
            Ok(ServiceRequest::SetUpOutput(endpoint)) => {
                Some(ServiceEvent::OutputSetUp(backend.set_up_output(&endpoint)))
            }
            Ok(ServiceRequest::Flush(_)) => None,
            Err(RecvTimeoutError::Timeout) => {
                look = true;
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if let Some(event) = event
            && emit(events, event).is_err()
        {
            return;
        }
    }
}

/// The UI is gone.
struct Closed;

fn emit(events: &Sender<AppEvent>, event: ServiceEvent) -> Result<(), Closed> {
    events
        .send_blocking(AppEvent::Service(event))
        .map_err(|_closed| Closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Fake {
        active: bool,
        looks: Rc<Cell<usize>>,
    }

    impl Backend for Fake {
        fn run(&mut self, action: ServiceAction) -> io::Result<()> {
            match action {
                ServiceAction::Start => self.active = true,
                ServiceAction::Stop => return Err(io::Error::other("busy")),
                _ => {}
            }
            Ok(())
        }

        fn snapshot(&mut self) -> ServiceSnapshot {
            self.looks.set(self.looks.get() + 1);
            ServiceSnapshot {
                daemon: ServiceManager::Available(service::Status {
                    installed: true,
                    active: self.active,
                    enabled: false,
                }),
                tray: control::TrayStatus {
                    running: false,
                    autostart: false,
                },
            }
        }

        fn save_tray(&mut self, _: &TrayConfig) -> io::Result<()> {
            Err(io::Error::other("read-only"))
        }

        fn set_up_output(&mut self, endpoint: &str) -> io::Result<()> {
            if endpoint == "{declined}" {
                Err(io::Error::other("declined"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn reports_results_and_only_changed_status() {
        let (tx, rx) = mpsc::channel();
        let (events_tx, events) = async_channel::unbounded();
        for request in [
            ServiceRequest::Run(ServiceAction::Start),
            ServiceRequest::Run(ServiceAction::Stop),
            ServiceRequest::SaveTray(TrayConfig::default()),
        ] {
            tx.send(request).unwrap();
        }
        drop(tx);
        run(Fake::default(), &rx, &events_tx, Duration::ZERO);
        let seen: Vec<String> = std::iter::from_fn(|| events.try_recv().ok())
            .map(|event| match event {
                AppEvent::Service(ServiceEvent::Status(s)) => match s.daemon {
                    ServiceManager::Available(d) => format!("active {}", d.active),
                    ServiceManager::Missing => "missing".into(),
                },
                AppEvent::Service(ServiceEvent::Finished { action, result }) => {
                    format!("{action:?} {}", result.is_ok())
                }
                AppEvent::Service(ServiceEvent::TraySaved(result)) => {
                    result.unwrap_err().to_string()
                }
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            seen,
            [
                "active false",
                "Start true",
                "active true",
                "Stop false",
                "read-only"
            ]
        );
    }

    #[test]
    fn an_output_is_set_up_by_the_backend_and_the_answer_comes_back() {
        let (requests, queue) = mpsc::channel();
        let (events, seen) = async_channel::unbounded();
        for endpoint in ["{0f1e}", "{declined}"] {
            requests
                .send(ServiceRequest::SetUpOutput(endpoint.to_owned()))
                .unwrap();
        }
        drop(requests);
        run(Fake::default(), &queue, &events, Duration::from_secs(60));
        let answers: Vec<_> = std::iter::from_fn(|| seen.try_recv().ok())
            .filter_map(|event| match event {
                AppEvent::Service(ServiceEvent::OutputSetUp(result)) => Some(result.is_ok()),
                _ => None,
            })
            .collect();
        assert_eq!(answers, [true, false]);
    }

    #[test]
    fn the_services_are_polled_only_while_somebody_watches() {
        let looks_for = |requests: &[ServiceRequest]| {
            let (tx, rx) = mpsc::channel();
            let (events, _seen) = async_channel::unbounded();
            for request in requests {
                tx.send(request.clone()).unwrap();
            }
            let fake = Fake::default();
            let looks = Rc::clone(&fake.looks);
            // The requests end while the thread waits, which ends the thread.
            let end = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                drop(tx);
            });
            run(fake, &rx, &events, Duration::from_millis(5));
            end.join().unwrap();
            looks.get()
        };
        let (on, off) = (
            ServiceRequest::Watch(Watch::On),
            ServiceRequest::Watch(Watch::Off),
        );
        assert_eq!(looks_for(&[]), 1);
        assert!(looks_for(std::slice::from_ref(&on)) > 3);
        assert_eq!(looks_for(&[on, off]), 2);
        assert_eq!(looks_for(&[ServiceRequest::Run(ServiceAction::Start)]), 2);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_that_dies_early_is_noticed_and_collected() {
        let start = |script: &str| {
            let child = std::process::Command::new("sh")
                .args(["-c", script])
                .spawn()
                .unwrap();
            let process = std::path::PathBuf::from(format!("/proc/{}", child.id()));
            (child, process)
        };
        let (child, process) = start("exit 3");
        let status = closed_within(child, Duration::from_secs(5)).unwrap();
        assert_eq!(status.and_then(|s| s.code()), Some(3));
        assert!(!process.exists(), "it is still there as a zombie");

        let (child, process) = start("sleep 0.3");
        assert_eq!(
            closed_within(child, Duration::from_millis(20)).unwrap(),
            None
        );
        assert!(process.exists());
        std::thread::sleep(Duration::from_millis(600));
        assert!(!process.exists(), "nobody collected it when it ended later");
    }

    #[test]
    fn service_errors_are_one_plain_sentence() {
        let raw = "systemctl start: Failed to connect to bus:\nNo medium found\nhint";
        let failure = ServiceFailure::of_action(ServiceAction::Start, &io::Error::other(raw));
        assert_eq!(
            failure.text(),
            "Could not start the sound engine: the system's service manager reported a problem"
        );
        assert_eq!(failure.detail.as_deref(), Some(raw));
        assert!(failure.full_text().ends_with(raw));
        let closed = io::Error::other(TrayError::Closed);
        assert_eq!(
            ServiceFailure::of_action(ServiceAction::StartTray, &closed).text(),
            "The tray could not start: it closed again right after it was started"
        );
    }
}
