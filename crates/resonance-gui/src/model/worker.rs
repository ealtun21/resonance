//! The IPC worker thread: the only place that talks to the daemon.

use super::event::AppEvent;
use super::profiles::{ProfileName, ProfileReader, SavedProfile};
use super::undo::Snapshot;
use async_channel::Sender;
use resonance_ipc::transport::{SyncClient, TransportError};
use resonance_ipc::{AbSlot, Command, DaemonState, Response};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

const STATE_INTERVAL: Duration = Duration::from_millis(33);
const META_INTERVAL: Duration = Duration::from_secs(1);
const RECONNECT_INTERVAL: Duration = Duration::from_millis(500);
/// A daemon restart fits in this window, so it does not blank the UI.
const CONN_GRACE: Duration = Duration::from_secs(3);
/// Long enough to ride out a device switch holding the daemon's state lock.
const TIMEOUT: Duration = Duration::from_secs(1);
/// For commands that read and convert files in the daemon.
const SLOW_TIMEOUT: Duration = Duration::from_secs(60);

/// What the model asks of the worker.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Request {
    Send(Command),
    /// An operation whose outcome the model waits for. `revision` comes back unchanged.
    Run {
        op: Op,
        revision: u64,
    },
    RefreshMeta,
    /// Everything queued before this has been dealt with.
    Flush(Flushed),
}

/// Tells whoever holds the other end that a thread's queue is empty, also by being dropped.
#[derive(Debug, Clone)]
pub(crate) struct Flushed(Sender<()>);

impl Flushed {
    pub(super) fn channel() -> (Self, async_channel::Receiver<()>) {
        let (done, wait) = async_channel::bounded(1);
        (Self(done), wait)
    }
}

impl PartialEq for Flushed {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }
}

impl Eq for Flushed {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterSave {
    Stay,
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Op {
    Save {
        name: ProfileName,
        then: AfterSave,
        /// The load whose sound is saved.
        load: u64,
    },
    Load {
        name: String,
        before: Snapshot,
    },
    Rename {
        from: String,
        to: ProfileName,
    },
    Duplicate {
        from: String,
        to: ProfileName,
    },
    Delete {
        name: String,
        /// Devices whose mapping goes with the profile.
        mapped: Vec<String>,
    },
    /// Store a preset file as a profile, then load it.
    Import {
        path: String,
        /// A free profile name; `None` leaves the choice to the daemon.
        name: Option<String>,
        before: Snapshot,
    },
    /// The live chain as a profile file.
    ExportLive {
        path: String,
    },
    ExportSaved {
        name: String,
        path: String,
    },
    StoreSlot {
        slot: AbSlot,
        step: SlotStep,
    },
    RecallSlot {
        slot: AbSlot,
        step: SlotStep,
        before: Snapshot,
    },
    /// Load `profile` whenever `node` becomes active, and now if it is.
    MapDevice {
        node: String,
        profile: String,
        before: Snapshot,
    },
}

/// What a slot is stored or recalled for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotStep {
    /// Only keep the sound there.
    Store,
    /// Go on editing in the other slot.
    Switch,
    /// Hear the other slot for a moment.
    Hear,
    /// Back from hearing it.
    Return,
}

impl Op {
    /// Whether it puts a profile in the place of what plays now.
    pub(super) const fn loads_profile(&self) -> bool {
        matches!(
            self,
            Self::Load { .. } | Self::Import { .. } | Self::MapDevice { .. }
        )
    }

    /// Whether it saves, exports or replaces what plays now. The steps of an A/B switch
    /// check that themselves.
    pub(super) const fn uses_live_chain(&self) -> bool {
        match self {
            Self::Save { .. }
            | Self::Load { .. }
            | Self::Import { .. }
            | Self::ExportLive { .. }
            | Self::MapDevice { .. }
            | Self::StoreSlot {
                step: SlotStep::Store,
                ..
            } => true,
            Self::Rename { .. }
            | Self::Duplicate { .. }
            | Self::Delete { .. }
            | Self::ExportSaved { .. }
            | Self::StoreSlot { .. }
            | Self::RecallSlot { .. } => false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OpOutput {
    Done,
    /// The profile name an imported file got.
    Imported(String),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CommandError {
    #[error("{0}")]
    Daemon(String),
    #[error("not connected to the sound engine")]
    NotConnected,
    #[error("the connection to the sound engine was lost")]
    Lost(#[source] TransportError),
    #[error("unexpected reply from the sound engine")]
    UnexpectedReply,
}

pub(crate) enum DaemonEvent {
    State(Box<DaemonState>),
    /// Link lost; the last state may still be shown.
    Reconnecting,
    /// The link is back, to a daemon that was started since.
    Restarted,
    /// Lost for longer than the grace period, or never reached.
    Disconnected,
    Profiles {
        names: Vec<String>,
        /// `None` when no file changed.
        saved: Option<HashMap<String, SavedProfile>>,
    },
    Mappings(Vec<(String, String)>),
    CommandFailed {
        command: Command,
        error: CommandError,
    },
    OpDone {
        op: Op,
        revision: u64,
        result: Result<OpOutput, CommandError>,
    },
}

/// One request, one reply.
pub(crate) trait Link {
    fn request(&mut self, cmd: Command) -> Result<Response, TransportError>;
}

struct DaemonLink(SyncClient);

impl Link for DaemonLink {
    fn request(&mut self, cmd: Command) -> Result<Response, TransportError> {
        if is_slow(&cmd) {
            // The polling connection's short timeout would report a long import as a lost daemon.
            SyncClient::connect_with_timeout(SLOW_TIMEOUT)?.send_recv(cmd)
        } else {
            self.0.send_recv(cmd)
        }
    }
}

const fn is_slow(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::ImportPreset { .. }
            | Command::LoadPreset { .. }
            | Command::LoadProfile { .. }
            | Command::MapOutputFor { .. }
            | Command::SetConvolutionIr { .. }
            | Command::RecallSlot { .. }
            // Rebuilds the chain with its impulse response.
            | Command::ApplyState { .. }
    )
}

pub(crate) fn spawn(requests: Receiver<Request>, events: Sender<AppEvent>) -> io::Result<()> {
    let profiles = resonance_ipc::paths::config_dir().join("profiles");
    std::thread::Builder::new()
        .name("resonance-ipc".into())
        .spawn(move || {
            let connect = || SyncClient::connect_with_timeout(TIMEOUT).map(DaemonLink);
            let pidfile = resonance_ipc::paths::runtime_dir().join("resonanced.pid");
            let mut worker = Worker::new(connect, requests, events, profiles, pidfile);
            while let Next::Wait(pause) = worker.step(Instant::now()) {
                std::thread::sleep(pause);
            }
        })
        .map(drop)
}

/// What the UI was told about the daemon last. Only an answered round makes it `Up`:
/// a daemon that accepts connections may still answer nothing.
#[derive(Clone, Copy)]
enum Health {
    Never,
    Up,
    Lost { since: Instant },
    Down,
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Wait(Duration),
    Stop,
}

/// Why a round ended early.
enum Halt {
    LinkLost,
    /// The UI is gone.
    Stop,
}

struct Worker<L, C> {
    connect: C,
    link: Option<L>,
    health: Health,
    /// Written once by every daemon, before it listens.
    pidfile: PathBuf,
    /// When the daemon wrote it that was connected last.
    daemon_start: Option<SystemTime>,
    requests: Receiver<Request>,
    events: Sender<AppEvent>,
    reader: ProfileReader,
    last_meta: Option<Instant>,
    names: Option<Vec<String>>,
    mappings: Option<Vec<(String, String)>>,
}

impl<L: Link, C: FnMut() -> Result<L, TransportError>> Worker<L, C> {
    fn new(
        connect: C,
        requests: Receiver<Request>,
        events: Sender<AppEvent>,
        profiles: PathBuf,
        pidfile: PathBuf,
    ) -> Self {
        Self {
            connect,
            link: None,
            health: Health::Never,
            pidfile,
            daemon_start: None,
            requests,
            events,
            reader: ProfileReader::new(profiles),
            last_meta: None,
            names: None,
            mappings: None,
        }
    }

    /// One round: connect if needed, send what is queued, poll.
    fn step(&mut self, now: Instant) -> Next {
        let mut link = if let Some(link) = self.link.take() {
            link
        } else {
            if self.reject_queued().is_err() {
                return Next::Stop;
            }
            let Ok(link) = (self.connect)() else {
                return self.still_down(now);
            };
            self.last_meta = None;
            if self.is_new_daemon() && self.emit(DaemonEvent::Restarted).is_err() {
                return Next::Stop;
            }
            link
        };
        match (self.serve(&mut link, now), self.health) {
            (Ok(()), _) => {
                self.link = Some(link);
                self.health = Health::Up;
                Next::Wait(STATE_INTERVAL)
            }
            (Err(Halt::LinkLost), Health::Up) => {
                self.health = Health::Lost { since: now };
                match self.emit(DaemonEvent::Reconnecting) {
                    Ok(()) => Next::Wait(STATE_INTERVAL),
                    Err(_) => Next::Stop,
                }
            }
            (Err(Halt::LinkLost), _) => self.still_down(now),
            (Err(Halt::Stop), _) => Next::Stop,
        }
    }

    /// Whether another process answers than the last time. Without a pidfile nobody knows.
    fn is_new_daemon(&mut self) -> bool {
        let start = std::fs::metadata(&self.pidfile).and_then(|file| file.modified());
        let Ok(start) = start else {
            return false;
        };
        self.daemon_start
            .replace(start)
            .is_some_and(|last| last != start)
    }

    fn still_down(&mut self, now: Instant) -> Next {
        let report = match self.health {
            Health::Never => true,
            Health::Lost { since } => now.saturating_duration_since(since) >= CONN_GRACE,
            Health::Up | Health::Down => false,
        };
        if report {
            self.health = Health::Down;
            if self.emit(DaemonEvent::Disconnected).is_err() {
                return Next::Stop;
            }
        }
        Next::Wait(RECONNECT_INTERVAL)
    }

    /// Nothing sent while disconnected may replay later on a different state.
    fn reject_queued(&mut self) -> Result<(), Halt> {
        while let Some(request) = self.next_request()? {
            match request {
                Request::Send(command) => self.emit(DaemonEvent::CommandFailed {
                    command,
                    error: CommandError::NotConnected,
                })?,
                Request::Run { op, revision } => self.emit(DaemonEvent::OpDone {
                    op,
                    revision,
                    result: Err(CommandError::NotConnected),
                })?,
                Request::RefreshMeta | Request::Flush(_) => {}
            }
        }
        Ok(())
    }

    fn next_request(&self) -> Result<Option<Request>, Halt> {
        match self.requests.try_recv() {
            Ok(request) => Ok(Some(request)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Halt::Stop),
        }
    }

    fn emit(&self, event: DaemonEvent) -> Result<(), Halt> {
        self.events
            .send_blocking(AppEvent::Daemon(event))
            .map_err(|_closed| Halt::Stop)
    }

    fn serve(&mut self, link: &mut L, now: Instant) -> Result<(), Halt> {
        while let Some(request) = self.next_request()? {
            self.handle(link, request)?;
        }
        match link.request(Command::GetState) {
            Ok(Response::State(state)) => self.emit(DaemonEvent::State(Box::new(state)))?,
            _ => return Err(Halt::LinkLost),
        }
        let due = self
            .last_meta
            .is_none_or(|last| now.saturating_duration_since(last) >= META_INTERVAL);
        if due {
            self.refresh_meta(link)?;
            self.last_meta = Some(now);
        }
        Ok(())
    }

    fn handle(&mut self, link: &mut L, request: Request) -> Result<(), Halt> {
        match request {
            Request::Send(command) => {
                if let Err(error) = expect_ok(link, command.clone()) {
                    let lost = matches!(error, CommandError::Lost(_));
                    self.emit(DaemonEvent::CommandFailed { command, error })?;
                    if lost {
                        return Err(Halt::LinkLost);
                    }
                }
            }
            Request::Run { op, revision } => {
                let result = self.run(link, &op)?;
                let lost = matches!(result, Err(CommandError::Lost(_)));
                self.last_meta = None;
                self.emit(DaemonEvent::OpDone {
                    op,
                    revision,
                    result,
                })?;
                if lost {
                    return Err(Halt::LinkLost);
                }
            }
            Request::RefreshMeta => self.last_meta = None,
            // Dropping it is the answer.
            Request::Flush(_) => {}
        }
        Ok(())
    }

    /// The outer error ends the round; the inner one is the operation's own outcome.
    fn run(&self, link: &mut L, op: &Op) -> Result<Result<OpOutput, CommandError>, Halt> {
        let cmd = match op.clone() {
            Op::Save { name, .. } => Command::SaveProfile {
                name: name.to_string(),
            },
            Op::Load { name, .. } => Command::LoadProfile { name },
            Op::Rename { from, to } => Command::RenameProfile {
                from,
                to: to.to_string(),
            },
            Op::Duplicate { from, to } => Command::DuplicateProfile {
                from,
                to: to.to_string(),
            },
            Op::ExportLive { path } => Command::ExportProfile { path },
            Op::ExportSaved { name, path } => Command::ExportProfileNamed { name, path },
            Op::StoreSlot { slot, .. } => Command::StoreSlot { slot },
            Op::RecallSlot { slot, .. } => Command::RecallSlot { slot },
            Op::MapDevice { node, profile, .. } => Command::MapOutputFor {
                node_name: node,
                profile,
            },
            Op::Import { path, name, .. } => return Ok(import(link, path, name)),
            Op::Delete { name, mapped } => {
                if let Err(e) = expect_ok(link, Command::DeleteProfile { name }) {
                    return Ok(Err(e));
                }
                // Mappings go only once the profile is really gone.
                for node_name in mapped {
                    let command = Command::UnmapOutputFor { node_name };
                    if let Err(error) = expect_ok(link, command.clone()) {
                        self.emit(DaemonEvent::CommandFailed { command, error })?;
                    }
                }
                return Ok(Ok(OpOutput::Done));
            }
        };
        Ok(expect_ok(link, cmd).map(|()| OpOutput::Done))
    }

    fn refresh_meta(&mut self, link: &mut L) -> Result<(), Halt> {
        // A failed read here leaves half a reply on the socket, so it must drop the link.
        match link.request(Command::ListProfiles) {
            Ok(Response::PresetList(names)) => {
                let saved = self.reader.refresh(&names);
                if saved.is_some() || self.names.as_ref() != Some(&names) {
                    self.names = Some(names.clone());
                    self.emit(DaemonEvent::Profiles { names, saved })?;
                }
            }
            Ok(_) => {}
            Err(_) => return Err(Halt::LinkLost),
        }
        match link.request(Command::ListMappings) {
            Ok(Response::Mappings(mappings)) => {
                if self.mappings.as_ref() != Some(&mappings) {
                    self.mappings = Some(mappings.clone());
                    self.emit(DaemonEvent::Mappings(mappings))?;
                }
            }
            Ok(_) => {}
            Err(_) => return Err(Halt::LinkLost),
        }
        Ok(())
    }
}

fn expect_ok(link: &mut impl Link, cmd: Command) -> Result<(), CommandError> {
    match link.request(cmd) {
        Ok(Response::Error(message)) => Err(CommandError::Daemon(message)),
        Ok(_) => Ok(()),
        Err(e) => Err(CommandError::Lost(e)),
    }
}

fn import(
    link: &mut impl Link,
    path: String,
    name: Option<String>,
) -> Result<OpOutput, CommandError> {
    let name = match link.request(Command::ImportPreset { path, name }) {
        Ok(Response::Imported(name)) => name,
        Ok(Response::Error(message)) => return Err(CommandError::Daemon(message)),
        Ok(_) => return Err(CommandError::UnexpectedReply),
        Err(e) => return Err(CommandError::Lost(e)),
    };
    expect_ok(link, Command::LoadProfile { name: name.clone() })?;
    Ok(OpOutput::Imported(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo;
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc;

    /// Scripted daemon shared by every connection the worker opens.
    #[derive(Default)]
    struct Script {
        up: Cell<bool>,
        /// Drop the connection when this command name arrives.
        lose_on: Cell<Option<&'static str>>,
        reject: Cell<Option<&'static str>>,
        log: RefCell<Vec<String>>,
    }

    struct FakeLink<'a>(&'a Script);

    fn name_of(cmd: &Command) -> String {
        let text = format!("{cmd:?}");
        text.split([' ', '{', '(']).next().unwrap().to_owned()
    }

    impl Link for FakeLink<'_> {
        fn request(&mut self, cmd: Command) -> Result<Response, TransportError> {
            let name = name_of(&cmd);
            if !self.0.up.get() || self.0.lose_on.get() == Some(name.as_str()) {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe).into());
            }
            self.0.log.borrow_mut().push(name.clone());
            if self.0.reject.get() == Some(name.as_str()) {
                return Ok(Response::Error("no".into()));
            }
            Ok(match cmd {
                Command::GetState => Response::State(demo::state()),
                Command::ListProfiles => Response::PresetList(vec!["A".into()]),
                Command::ListMappings => Response::Mappings(Vec::new()),
                Command::ImportPreset { .. } => Response::Imported("Rock".into()),
                _ => Response::Ok,
            })
        }
    }

    fn before() -> Snapshot {
        Snapshot {
            preamp_db: 0.0,
            enabled: true,
            bands: Vec::new(),
            effects: resonance_ipc::EffectsState::default(),
            dither_bits: None,
            phase: crate::model::profiles::Phase::Minimum,
            convolution: None,
            slot: AbSlot::A,
            origin: crate::model::undo::Origin::default(),
        }
    }

    struct Rig<'a, C> {
        worker: Worker<FakeLink<'a>, C>,
        requests: mpsc::Sender<Request>,
        events: async_channel::Receiver<AppEvent>,
        now: Instant,
        script: &'a Script,
        dir: tempfile::TempDir,
    }

    fn rig<'a>(
        script: &'a Script,
    ) -> Rig<'a, impl FnMut() -> Result<FakeLink<'a>, TransportError>> {
        let (requests, rx) = mpsc::channel();
        let (tx, events) = async_channel::unbounded();
        let dir = tempfile::tempdir().unwrap();
        let connect = move || {
            if script.up.get() {
                Ok(FakeLink(script))
            } else {
                Err(io::Error::from(io::ErrorKind::NotFound).into())
            }
        };
        Rig {
            worker: Worker::new(
                connect,
                rx,
                tx,
                dir.path().to_owned(),
                dir.path().join("pid"),
            ),
            requests,
            events,
            now: Instant::now(),
            script,
            dir,
        }
    }

    impl<'a, C: FnMut() -> Result<FakeLink<'a>, TransportError>> Rig<'a, C> {
        /// Run one round and describe what came out.
        fn step(&mut self) -> Vec<String> {
            let Next::Wait(pause) = self.worker.step(self.now) else {
                return vec!["stop".into()];
            };
            self.now += pause;
            std::iter::from_fn(|| self.events.try_recv().ok())
                .map(|event| match event {
                    AppEvent::Daemon(e) => describe(&e),
                    _ => "other".into(),
                })
                .collect()
        }

        fn send(&self, request: Request) {
            self.requests.send(request).unwrap();
        }

        fn run(&self, op: Op) {
            self.send(Request::Run { op, revision: 7 });
        }

        fn log(&self) -> Vec<String> {
            self.script.log.take()
        }
    }

    fn describe(event: &DaemonEvent) -> String {
        match event {
            DaemonEvent::State(_) => "state".into(),
            DaemonEvent::Reconnecting => "reconnecting".into(),
            DaemonEvent::Restarted => "restarted".into(),
            DaemonEvent::Disconnected => "disconnected".into(),
            DaemonEvent::Profiles { .. } => "profiles".into(),
            DaemonEvent::Mappings(_) => "mappings".into(),
            DaemonEvent::CommandFailed { error, .. } => format!("failed: {error}"),
            DaemonEvent::OpDone {
                revision, result, ..
            } => match result {
                Ok(out) => format!("op {revision}: {out:?}"),
                Err(e) => format!("op {revision}: {e}"),
            },
        }
    }

    #[test]
    fn polls_state_every_round_and_meta_every_second() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        assert_eq!(rig.step(), ["state", "profiles", "mappings"]);
        let rounds = 31;
        for _ in 0..rounds {
            assert_eq!(rig.step(), ["state"]);
        }
        let polls = |log: &[String]| log.iter().filter(|c| *c == "ListProfiles").count();
        // 31 rounds of 33 ms: the second is over on the last one.
        assert_eq!(polls(&rig.log()), 2);
        rig.send(Request::RefreshMeta);
        rig.step();
        assert_eq!(polls(&rig.log()), 1);
    }

    #[test]
    fn reports_disconnected_at_once_when_never_connected_then_connects() {
        let script = Script::default();
        let mut rig = rig(&script);
        assert_eq!(rig.step(), ["disconnected"]);
        assert!(rig.step().is_empty());
        script.up.set(true);
        assert_eq!(rig.step(), ["state", "profiles", "mappings"]);
    }

    #[test]
    fn a_short_loss_stays_inside_the_grace_period() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        rig.step();
        script.up.set(false);
        assert_eq!(rig.step(), ["reconnecting"]);
        for _ in 0..4 {
            assert!(rig.step().is_empty());
        }
        script.up.set(true);
        assert_eq!(rig.step(), ["state"]);
    }

    #[test]
    fn a_new_daemon_is_told_from_a_stall_however_quick_it_starts() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        let pidfile = rig.dir.path().join("pid");
        let started = |secs| {
            let file = std::fs::File::create(&pidfile).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
            file.set_modified(time).unwrap();
        };
        started(1);
        assert_eq!(rig.step(), ["state", "profiles", "mappings"]);
        let stall: &[&str] = &["state"];
        for (restart, events) in [(None, stall), (Some(2), &["restarted", "state"])] {
            script.lose_on.set(Some("GetState"));
            assert_eq!(rig.step(), ["reconnecting"]);
            script.lose_on.set(None);
            restart.into_iter().for_each(started);
            assert_eq!(rig.step()[..events.len()], *events);
        }
    }

    #[test]
    fn a_long_loss_is_reported_once() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        rig.step();
        script.up.set(false);
        let start = rig.now;
        let mut reported = Vec::new();
        for _ in 0..12 {
            let at = rig.now - start;
            if rig.step().contains(&"disconnected".to_owned()) {
                reported.push(at);
            }
        }
        assert_eq!(reported.len(), 1);
        assert!(reported[0] >= CONN_GRACE && reported[0] < CONN_GRACE + RECONNECT_INTERVAL * 2);
    }

    /// A daemon that accepts connections but answers nothing, such as an old one.
    #[test]
    fn a_daemon_that_never_answers_counts_as_disconnected() {
        let script = Script::default();
        script.up.set(true);
        script.lose_on.set(Some("GetState"));
        let mut rig = rig(&script);
        let start = rig.now;
        assert_eq!(rig.step(), ["disconnected"]);
        assert!(rig.now - start >= RECONNECT_INTERVAL);
        assert!(rig.step().is_empty());

        script.lose_on.set(None);
        assert_eq!(rig.step(), ["state", "profiles", "mappings"]);
        script.lose_on.set(Some("GetState"));
        assert_eq!(rig.step(), ["reconnecting"]);
        let lost = rig.now;
        let mut events = Vec::new();
        while rig.now - lost < CONN_GRACE + RECONNECT_INTERVAL * 2 {
            events.extend(rig.step());
        }
        assert_eq!(events, ["disconnected"]);
    }

    #[test]
    fn a_flush_is_answered_after_the_commands_before_it() {
        for up in [true, false] {
            let script = Script::default();
            script.up.set(up);
            let mut rig = rig(&script);
            rig.step();
            rig.log();
            let (flushed, wait) = Flushed::channel();
            rig.send(Request::Send(Command::SetPower { enabled: false }));
            rig.send(Request::Flush(flushed));
            assert_eq!(wait.try_recv(), Err(async_channel::TryRecvError::Empty));
            rig.step();
            assert_eq!(wait.try_recv(), Err(async_channel::TryRecvError::Closed));
            assert_eq!(rig.log().contains(&"SetPower".to_owned()), up);
        }
    }

    #[test]
    fn a_whole_chain_command_gets_the_patient_connection() {
        let state = demo::state();
        assert!(is_slow(&Command::ApplyState {
            preamp_db: state.preamp_db,
            enabled: state.enabled,
            bands: state.bands,
            effects: state.effects,
        }));
        assert!(!is_slow(&Command::GetState));
    }

    #[test]
    fn commands_issued_while_disconnected_are_rejected_not_replayed() {
        let script = Script::default();
        let mut rig = rig(&script);
        rig.step();
        rig.send(Request::Send(Command::SetPower { enabled: false }));
        rig.run(Op::Load {
            name: "A".into(),
            before: before(),
        });
        script.up.set(true);
        let events = rig.step();
        assert_eq!(
            events[..2],
            [
                "failed: not connected to the sound engine",
                "op 7: not connected to the sound engine"
            ]
        );
        assert_eq!(rig.log(), ["GetState", "ListProfiles", "ListMappings"]);
    }

    #[test]
    fn a_daemon_refusal_keeps_the_link_but_a_lost_link_reports_the_command() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        rig.step();
        script.reject.set(Some("SetPreamp"));
        rig.send(Request::Send(Command::SetPreamp { db: 1.0 }));
        assert_eq!(rig.step(), ["failed: no", "state"]);

        script.lose_on.set(Some("SaveProfile"));
        rig.run(Op::Save {
            name: ProfileName::parse("A").unwrap(),
            then: AfterSave::Stay,
            load: 0,
        });
        assert_eq!(
            rig.step(),
            [
                "op 7: the connection to the sound engine was lost",
                "reconnecting"
            ]
        );
    }

    #[test]
    fn import_loads_the_new_profile_only_when_it_was_stored() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        rig.step();
        rig.log();
        let import = Op::Import {
            path: "r".into(),
            name: None,
            before: before(),
        };
        rig.run(import.clone());
        assert_eq!(rig.step(), ["op 7: Imported(\"Rock\")", "state"]);
        assert_eq!(rig.log()[..2], ["ImportPreset", "LoadProfile"]);

        script.reject.set(Some("ImportPreset"));
        rig.run(import.clone());
        assert_eq!(rig.step(), ["op 7: no", "state"]);
        assert!(!rig.log().contains(&"LoadProfile".to_owned()));
    }

    #[test]
    fn delete_keeps_mappings_when_the_daemon_refuses() {
        let script = Script::default();
        script.up.set(true);
        let mut rig = rig(&script);
        rig.step();
        let delete = Op::Delete {
            name: "A".into(),
            mapped: vec!["n1".into(), "n2".into()],
        };
        script.reject.set(Some("DeleteProfile"));
        rig.run(delete.clone());
        rig.step();
        assert!(!rig.log().contains(&"UnmapOutputFor".to_owned()));
        script.reject.set(None);
        rig.run(delete);
        rig.step();
        assert_eq!(
            rig.log()[..3],
            ["DeleteProfile", "UnmapOutputFor", "UnmapOutputFor"]
        );
    }

    #[test]
    fn stops_when_the_ui_is_gone() {
        for up in [true, false] {
            let script = Script::default();
            script.up.set(up);
            let mut rig = rig(&script);
            rig.requests = mpsc::channel().0;
            assert_eq!(rig.step(), ["stop"]);
        }
    }
}
