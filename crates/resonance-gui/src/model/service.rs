//! Worker thread for the daemon service and the tray, whose calls can take seconds.

use super::event::AppEvent;
use super::worker::Flushed;
use async_channel::Sender;
use resonance_ipc::service;
use resonance_ipc::tray::{TrayConfig, autostart, control};
use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServiceAction {
    Start,
    Stop,
    Restart,
    /// Also starts the daemon.
    EnableAutostart,
    /// Also stops the daemon.
    DisableAutostart,
    Install,
    StartTray,
    StopTray,
    EnableTrayAutostart,
    DisableTrayAutostart,
}

impl ServiceAction {
    pub(crate) const fn done_text(self) -> &'static str {
        match self {
            Self::Start => "Daemon started",
            Self::Stop => "Daemon stopped",
            Self::Restart => "Daemon restarted",
            Self::EnableAutostart => "Daemon starts at login",
            Self::DisableAutostart => "Daemon no longer starts at login",
            Self::Install => "Daemon service installed",
            Self::StartTray => "Tray started",
            Self::StopTray => "Tray stopped",
            Self::EnableTrayAutostart => "Tray starts at login",
            Self::DisableTrayAutostart => "Tray no longer starts at login",
        }
    }

    pub(crate) const fn failed_text(self) -> &'static str {
        match self {
            Self::Start => "Could not start the daemon",
            Self::Stop => "Could not stop the daemon",
            Self::Restart => "Could not restart the daemon",
            Self::EnableAutostart | Self::DisableAutostart => "Could not change daemon autostart",
            Self::Install => "Could not install the daemon service",
            Self::StartTray => "Could not start the tray",
            Self::StopTray => "Could not stop the tray",
            Self::EnableTrayAutostart | Self::DisableTrayAutostart => {
                "Could not change tray autostart"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServiceRequest {
    Run(ServiceAction),
    SaveTray(TrayConfig),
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
}

/// The system calls, separated so tests never touch the real service.
pub(crate) trait Backend {
    fn run(&mut self, action: ServiceAction) -> io::Result<()>;
    fn snapshot(&mut self) -> ServiceSnapshot;
    fn save_tray(&mut self, config: &TrayConfig) -> io::Result<()>;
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
            ServiceAction::Install => service::install(),
            ServiceAction::StartTray => control::start(),
            ServiceAction::StopTray => control::stop().map(drop),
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
    loop {
        let snapshot = backend.snapshot();
        if last != Some(snapshot) {
            last = Some(snapshot);
            if emit(events, ServiceEvent::Status(snapshot)).is_err() {
                return;
            }
        }
        let event = match requests.recv_timeout(poll) {
            Ok(ServiceRequest::Run(action)) => Some(ServiceEvent::Finished {
                action,
                result: backend.run(action),
            }),
            Ok(ServiceRequest::SaveTray(config)) => {
                Some(ServiceEvent::TraySaved(backend.save_tray(&config)))
            }
            Ok(ServiceRequest::Flush(_)) | Err(RecvTimeoutError::Timeout) => None,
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
    use std::sync::mpsc;

    pub(super) struct Fake {
        active: bool,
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
        run(Fake { active: false }, &rx, &events_tx, Duration::ZERO);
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
}
