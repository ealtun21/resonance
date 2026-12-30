//! UI-independent state of the GUI. The UI owns one [`Model`], calls its methods
//! on user input, feeds it every [`AppEvent`], and re-renders what
//! [`Model::apply_event`], [`Model::tick`] and [`Model::take_changes`] report.

pub(crate) mod actions;
pub(crate) mod browser;
pub(crate) mod demo;
pub(crate) mod event;
pub(crate) mod format;
pub(crate) mod labels;
pub(crate) mod library;
mod pending;
pub(crate) mod prefs;
pub(crate) mod profiles;
pub(crate) mod reference;
pub(crate) mod service;
pub(crate) mod session;
pub(crate) mod startup;
pub(crate) mod tone;
pub(crate) mod undo;
pub(crate) mod worker;

use actions::AxisLock;
use async_channel::Sender as EventSender;
use browser::{FileDialog, FsJob, Purpose};
use event::{AppEvent, Changes};
use library::{Action, ProfileEvent};
use pending::{Overlay, Pending};
use prefs::Prefs;
use profiles::{SavedProfile, with_causes};
use resonance_ipc::tray::TrayConfig;
use resonance_ipc::{AbSlot, Command, DaemonState, Meters};
use service::{ServiceAction, ServiceEvent, ServiceRequest, ServiceSnapshot};
use startup::RunMode;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use undo::{History, Snapshot};
use worker::{DaemonEvent, Flushed, Op, Request};

const STATUS_TTL: Duration = Duration::from_secs(4);
const CLIP_HOLD: Duration = Duration::from_millis(250);
/// Writes of `gui.toml` wait this long, so a window resize is one write.
const PREFS_DELAY: Duration = Duration::from_millis(500);
const NOT_CONNECTED: &str = "Not connected to the daemon";

/// The last snapshot, without its meters.
pub(crate) struct Live {
    raw: DaemonState,
    /// `raw` with the user's unconfirmed edits on top.
    view: DaemonState,
    /// Encoded `view`, to notice real changes cheaply.
    print: Option<Vec<u8>>,
}

pub(crate) enum Connection {
    /// No answer yet since startup.
    Connecting,
    Connected(Box<Live>),
    /// Lost moments ago: show the last state, accept no edits.
    Reconnecting(Box<Live>),
    Disconnected,
}

impl Connection {
    pub(crate) fn state(&self) -> Option<&DaemonState> {
        self.live().map(|l| &l.view)
    }

    pub(crate) const fn is_connected(&self) -> bool {
        matches!(self, Self::Connected(_))
    }

    const fn live(&self) -> Option<&Live> {
        match self {
            Self::Connected(live) | Self::Reconnecting(live) => Some(live),
            Self::Connecting | Self::Disconnected => None,
        }
    }

    const fn live_mut(&mut self) -> Option<&mut Live> {
        match self {
            Self::Connected(live) | Self::Reconnecting(live) => Some(live),
            Self::Connecting | Self::Disconnected => None,
        }
    }
}

/// The part of a snapshot that changes 30 times a second.
#[derive(Debug, Clone, Default)]
pub(crate) struct MeterFrame {
    pub(crate) meters: Meters,
    /// 16 log-spaced bins, 0 to 1.
    pub(crate) spectrum: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusKind {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) kind: StatusKind,
    pub(crate) text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Daemon,
    /// Sample data: nothing is sent, edits apply directly.
    Demo,
}

/// What the current profile is compared against to spot loads made elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SeenPreset {
    NotYet,
    Seen(Option<String>),
}

#[derive(Debug, Clone, Copy)]
struct Slots {
    a: bool,
    b: bool,
    /// The slot stored or recalled last, and the edit count at that moment.
    last: Option<(AbSlot, u64)>,
}

impl Slots {
    const EMPTY: Self = Self {
        a: false,
        b: false,
        last: None,
    };
}

pub(crate) struct Model {
    source: Source,
    requests: Sender<Request>,
    service_requests: Sender<ServiceRequest>,
    file_jobs: Sender<FsJob>,

    connection: Connection,
    overlay: Overlay,
    frame: MeterFrame,
    frame_print: Option<Vec<u8>>,
    clip_until: Option<Instant>,

    profiles: Vec<String>,
    saved: HashMap<String, SavedProfile>,
    mappings: Vec<(String, String)>,
    presets: Vec<String>,
    seen_preset: SeenPreset,
    /// Profile or preset file the chain came from, also after a save or rename.
    current: Option<String>,
    profile_events: Vec<ProfileEvent>,
    slots: Slots,
    peek: Option<library::Peek>,

    service: Option<ServiceSnapshot>,
    service_busy: Option<ServiceAction>,
    tray: TrayConfig,
    /// Tray settings the service thread has not written yet.
    tray_saves: usize,

    selected: usize,
    lock: Option<AxisLock>,
    history: History,
    dirty: bool,
    /// Counts edits, so a save only clears `dirty` if nothing changed meanwhile.
    revision: u64,

    dialog: Option<FileDialog>,
    picked: Option<(Purpose, PathBuf)>,
    status: Option<(Status, Instant)>,

    prefs: Prefs,
    /// `None`: never written (demo mode and tests).
    prefs_path: Option<PathBuf>,
    prefs_due: Option<Instant>,
    legacy_reference: Option<String>,

    changes: Changes,
    /// Always zero outside tests, which move time with it.
    skew: Duration,
}

/// Receiving ends of a model's request channels.
struct Workers {
    requests: Receiver<Request>,
    service: Receiver<ServiceRequest>,
    files: Receiver<FsJob>,
}

impl Model {
    /// Load the preferences and start the background threads, which report on `events`.
    pub(crate) fn start(mode: RunMode, events: &EventSender<AppEvent>) -> Self {
        let loaded = prefs::load(&prefs::default_path(), &prefs::legacy_path());
        let first_run = loaded.first_run;
        let (source, path) = match mode {
            RunMode::Demo => (Source::Demo, None),
            RunMode::Normal | RunMode::NoAutostart => (Source::Daemon, Some(prefs::default_path())),
        };
        let (mut model, workers) = Self::new(source, loaded, path);
        model.start_file_worker(workers.files, events);
        match source {
            Source::Demo => model.load_demo(),
            Source::Daemon => {
                model.tray = TrayConfig::load();
                model.report_spawn(worker::spawn(workers.requests, events.clone()));
                model.report_spawn(service::spawn(workers.service, events.clone()));
                if first_run {
                    model.save_prefs_soon();
                }
            }
        }
        model
    }

    fn new(source: Source, loaded: prefs::Loaded, prefs_path: Option<PathBuf>) -> (Self, Workers) {
        let (requests, requests_rx) = mpsc::channel();
        let (service_requests, service_rx) = mpsc::channel();
        let (file_jobs, files_rx) = mpsc::channel();
        let mut model = Self {
            source,
            requests,
            service_requests,
            file_jobs,
            connection: Connection::Connecting,
            overlay: Overlay::default(),
            frame: MeterFrame::default(),
            frame_print: None,
            clip_until: None,
            profiles: Vec::new(),
            saved: HashMap::new(),
            mappings: Vec::new(),
            presets: Vec::new(),
            seen_preset: SeenPreset::NotYet,
            current: None,
            profile_events: Vec::new(),
            slots: Slots::EMPTY,
            peek: None,
            service: None,
            service_busy: None,
            tray: TrayConfig::default(),
            tray_saves: 0,
            selected: 0,
            lock: None,
            history: History::default(),
            dirty: false,
            revision: 0,
            dialog: None,
            picked: None,
            status: None,
            prefs: loaded.prefs,
            prefs_path: prefs_path.filter(|_| !loaded.keep_file),
            prefs_due: None,
            legacy_reference: loaded.legacy_reference,
            changes: Changes::NONE,
            skew: Duration::ZERO,
        };
        if let Some(problem) = loaded.problem {
            model.fail("Settings not loaded", &problem);
        }
        let workers = Workers {
            requests: requests_rx,
            service: service_rx,
            files: files_rx,
        };
        (model, workers)
    }

    fn start_file_worker(&mut self, jobs: Receiver<FsJob>, events: &EventSender<AppEvent>) {
        self.report_spawn(browser::spawn(jobs, events.clone()));
    }

    fn report_spawn(&mut self, result: io::Result<()>) {
        if let Err(e) = result {
            self.fail("Could not start a background thread", &e);
        }
    }

    fn load_demo(&mut self) {
        self.prefs.per_channel_eq = true;
        self.profiles = demo::profiles();
        self.saved = demo::saved();
        self.mappings = demo::mappings();
        self.on_state(demo::state());
    }

    fn now(&self) -> Instant {
        Instant::now() + self.skew
    }

    // ── Events and time ──────────────────────────────────────────────────────

    /// Take in one background event; returns what to re-render.
    pub(crate) fn apply_event(&mut self, event: AppEvent) -> Changes {
        match event {
            AppEvent::Daemon(event) => self.on_daemon(event),
            AppEvent::Service(event) => self.on_service(event),
            AppEvent::Files(event) => self.on_files(event),
            // placeholder: the reference module handles its payload after integration
            AppEvent::Reference(_) => self.changes |= Changes::REFERENCE,
        }
        self.tick()
    }

    /// Expire timed things. Call about every 100 ms, as no event may arrive while offline.
    pub(crate) fn tick(&mut self) -> Changes {
        let now = self.now();
        if self.status.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.status = None;
            self.changes |= Changes::STATUS;
        }
        if self.clip_until.is_some_and(|until| now >= until) {
            self.clip_until = None;
            self.changes |= Changes::METERS;
        }
        if self.overlay.has_expired(now) {
            self.refresh_view();
        }
        if self.prefs_due.is_some_and(|due| now >= due) {
            self.flush_prefs();
        }
        self.take_changes()
    }

    /// What user actions changed since the last call.
    pub(crate) const fn take_changes(&mut self) -> Changes {
        std::mem::replace(&mut self.changes, Changes::NONE)
    }

    fn on_daemon(&mut self, event: DaemonEvent) {
        match event {
            DaemonEvent::State(state) => self.on_state(*state),
            DaemonEvent::Reconnecting => {
                self.connection =
                    match std::mem::replace(&mut self.connection, Connection::Disconnected) {
                        Connection::Connected(live) => Connection::Reconnecting(live),
                        other => other,
                    };
                // The slots live in the daemon's memory.
                self.slots = Slots::EMPTY;
                self.peek = None;
                self.changes |= Changes::CONNECTION;
            }
            DaemonEvent::Disconnected => {
                self.connection = Connection::Disconnected;
                self.overlay.clear();
                self.frame = MeterFrame::default();
                self.frame_print = None;
                self.clip_until = None;
                self.changes |= Changes::CONNECTION | Changes::STATE | Changes::METERS;
            }
            DaemonEvent::Profiles { names, saved } => {
                self.profiles = names;
                if let Some(saved) = saved {
                    self.saved = saved;
                }
                self.changes |= Changes::PROFILES;
            }
            DaemonEvent::Mappings(mappings) => {
                self.mappings = mappings;
                self.changes |= Changes::MAPPINGS;
            }
            DaemonEvent::Presets(presets) => {
                self.presets = presets;
                self.changes |= Changes::PROFILES;
            }
            DaemonEvent::CommandFailed { command, error } => {
                self.overlay.clear_set_by(&command);
                self.refresh_view();
                self.fail("Daemon", &error);
            }
            DaemonEvent::OpDone {
                op,
                revision,
                result,
            } => self.on_op_done(op, revision, result),
        }
    }

    fn on_state(&mut self, mut raw: DaemonState) {
        let now = self.now();
        let frame = MeterFrame {
            meters: std::mem::take(&mut raw.meters),
            spectrum: std::mem::take(&mut raw.spectrum),
        };
        let print = postcard::to_stdvec(&(&frame.meters, &frame.spectrum)).ok();
        if print.is_none() || print != self.frame_print {
            self.changes |= Changes::METERS;
        }
        if frame.meters.clip {
            self.clip_until = Some(now + CLIP_HOLD);
        }
        self.frame = frame;
        self.frame_print = print;

        self.overlay.settle(&raw);
        self.follow_preset(raw.current_preset.clone());
        if let Connection::Connected(live) = &mut self.connection {
            live.raw = raw;
        } else {
            self.connection = Connection::Connected(Box::new(Live {
                view: raw.clone(),
                raw,
                print: None,
            }));
            self.changes |= Changes::CONNECTION;
            self.request(Request::RefreshPresets);
        }
        self.refresh_view();
    }

    /// Rebuild the shown state from the last snapshot and the pending edits.
    fn refresh_view(&mut self) {
        let now = self.now();
        let Some(live) = self.connection.live_mut() else {
            return;
        };
        live.view = self.overlay.patch(&live.raw, now);
        if self.source == Source::Demo {
            live.raw = live.view.clone();
            self.overlay.clear();
        }
        let print = postcard::to_stdvec(&live.view).ok();
        if print.is_none() || print != live.print {
            self.changes |= Changes::STATE;
        }
        live.print = print;
        let bands = live.view.bands.len();
        self.selected = self.selected.min(bands.saturating_sub(1));
        self.lock = self.lock.filter(|l| l.band < bands);
    }

    fn on_service(&mut self, event: ServiceEvent) {
        match event {
            ServiceEvent::Status(snapshot) => self.service = Some(snapshot),
            ServiceEvent::Finished { action, result } => {
                if self.service_busy == Some(action) {
                    self.service_busy = None;
                }
                match result {
                    Ok(()) => self.say(action.done_text()),
                    Err(e) => self.fail(action.failed_text(), &e),
                }
            }
            ServiceEvent::TraySaved(result) => {
                self.tray_saves = self.tray_saves.saturating_sub(1);
                if let Err(e) = result {
                    self.fail("Could not save the tray settings", &e);
                }
            }
        }
        self.changes |= Changes::SERVICE;
    }

    // ── Read access ──────────────────────────────────────────────────────────

    pub(crate) const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The daemon's state with unconfirmed edits applied. Its meters and spectrum
    /// are always empty: use [`Self::frame`].
    pub(crate) fn state(&self) -> Option<&DaemonState> {
        self.connection.state()
    }

    pub(crate) const fn frame(&self) -> &MeterFrame {
        &self.frame
    }

    /// Clipped within the last 250 ms.
    pub(crate) const fn is_clipping(&self) -> bool {
        self.clip_until.is_some()
    }

    pub(crate) const fn service(&self) -> Option<&ServiceSnapshot> {
        self.service.as_ref()
    }

    /// The daemon or tray action still running.
    pub(crate) const fn service_busy(&self) -> Option<ServiceAction> {
        self.service_busy
    }

    pub(crate) const fn tray(&self) -> &TrayConfig {
        &self.tray
    }

    pub(crate) fn status(&self) -> Option<&Status> {
        self.status.as_ref().map(|(status, _)| status)
    }

    pub(crate) const fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub(crate) fn has_slot(&self, slot: AbSlot) -> bool {
        match slot {
            AbSlot::A => self.slots.a,
            AbSlot::B => self.slots.b,
        }
    }

    /// The slot whose sound is playing: stored or recalled last, with no edit since.
    pub(crate) fn active_slot(&self) -> Option<AbSlot> {
        self.slots
            .last
            .filter(|(_, revision)| *revision == self.revision)
            .map(|(slot, _)| slot)
    }

    // ── Status line ──────────────────────────────────────────────────────────

    /// Show a message for four seconds.
    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Info, text.into());
    }

    pub(crate) fn say_error(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Error, text.into());
    }

    fn fail(&mut self, what: &str, error: &dyn std::error::Error) {
        self.say_error(format!("{what}: {}", with_causes(error)));
    }

    fn set_status(&mut self, kind: StatusKind, text: String) {
        self.status = Some((Status { kind, text }, self.now() + STATUS_TTL));
        self.changes |= Changes::STATUS;
    }

    // ── Preferences ──────────────────────────────────────────────────────────

    pub(crate) const fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    pub(crate) fn update_prefs(&mut self, change: impl FnOnce(&mut Prefs)) {
        let before = self.prefs.clone();
        change(&mut self.prefs);
        if self.prefs != before {
            self.changes |= Changes::PREFS;
            self.save_prefs_soon();
        }
    }

    fn save_prefs_soon(&mut self) {
        self.prefs_due = Some(self.now() + PREFS_DELAY);
    }

    /// Write unsaved preferences now. Call before exiting.
    pub(crate) fn flush_prefs(&mut self) {
        if self.prefs_due.take().is_some()
            && let Some(path) = &self.prefs_path
            && let Err(e) = prefs::save(path, &self.prefs)
        {
            self.fail("Settings not saved", &e);
        }
    }

    /// Closed once the background threads have done what was asked of them so far.
    fn flush(&self) -> [async_channel::Receiver<()>; 2] {
        let (daemon, daemon_done) = Flushed::channel();
        let (service, service_done) = Flushed::channel();
        // A stopped thread has nothing left to do, and drops its end.
        let _stopped = self.requests.send(Request::Flush(daemon));
        let _stopped = self.service_requests.send(ServiceRequest::Flush(service));
        [daemon_done, service_done]
    }

    /// The old GUI's reference settings as JSON, once, on the run that imports them.
    pub(crate) const fn take_legacy_reference(&mut self) -> Option<String> {
        self.legacy_reference.take()
    }

    // ── Commands, undo and dirty ─────────────────────────────────────────────

    /// Send a command that is not part of the undoable chain.
    pub(crate) fn send(&mut self, cmd: Command) {
        self.send_with(cmd, []);
    }

    /// Send a chain edit: one undo step (merged with its neighbours), unsaved.
    pub(crate) fn edit(&mut self, cmd: Command) {
        self.edit_with(cmd, []);
    }

    fn send_with(&mut self, cmd: Command, expected: impl IntoIterator<Item = Pending>) {
        if self.check_connected() {
            self.request(Request::Send(cmd));
            self.expect(expected);
        }
    }

    fn edit_with(&mut self, cmd: Command, expected: impl IntoIterator<Item = Pending>) {
        if !self.check_connected() {
            return;
        }
        let now = self.now();
        if let Some(live) = self.connection.live() {
            self.history.record(now, || snapshot(&live.view));
        }
        self.touch();
        self.send_with(cmd, expected);
    }

    /// Every edit until [`Self::end_gesture`] is one undo step, such as a drag.
    pub(crate) const fn begin_gesture(&mut self) {
        self.history.begin_gesture();
    }

    pub(crate) const fn end_gesture(&mut self) {
        self.history.end_gesture();
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.connection.is_connected() && self.history.can_undo()
    }

    pub(crate) const fn can_redo(&self) -> bool {
        self.connection.is_connected() && self.history.can_redo()
    }

    pub(crate) fn undo(&mut self) {
        if let Some(current) = self.chain_snapshot()
            && let Some(target) = self.history.undo(current)
        {
            self.apply_snapshot(target);
            self.say("Undone");
        }
    }

    pub(crate) fn redo(&mut self) {
        if let Some(current) = self.chain_snapshot()
            && let Some(target) = self.history.redo(current)
        {
            self.apply_snapshot(target);
            self.say("Redone");
        }
    }

    /// Replace the chain as one undo step of its own.
    pub(crate) fn restore(&mut self, target: Snapshot) {
        if let Some(current) = self.chain_snapshot()
            && current != target
        {
            self.history.record_alone(current);
            self.apply_snapshot(target);
        }
    }

    /// The editable chain as shown, while connected.
    pub(crate) fn chain_snapshot(&mut self) -> Option<Snapshot> {
        self.check_connected()
            .then(|| self.connection.state().map(snapshot))
            .flatten()
    }

    fn apply_snapshot(&mut self, target: Snapshot) {
        let Snapshot {
            preamp_db,
            enabled,
            bands,
            effects,
            dither_bits,
        } = target;
        let dither_changes = self.state().is_some_and(|s| s.dither_bits != dither_bits);
        self.touch();
        self.send_with(
            Command::ApplyState {
                preamp_db,
                enabled,
                bands: bands.clone(),
                effects: effects.clone(),
            },
            [
                Pending::Preamp(preamp_db),
                Pending::Power(enabled),
                Pending::Bands(bands),
                Pending::Effects(effects),
            ],
        );
        // `ApplyState` leaves the dither alone.
        if dither_changes {
            self.send_with(
                Command::SetDither { bits: dither_bits },
                [Pending::Dither(dither_bits)],
            );
        }
    }

    /// The chain now differs from what is saved.
    const fn touch(&mut self) {
        self.dirty = true;
        self.revision += 1;
        self.changes = Changes::union(self.changes, Changes::STATE);
    }

    fn check_connected(&mut self) -> bool {
        let connected = self.connection.is_connected();
        if !connected {
            self.say_error(NOT_CONNECTED);
        }
        connected
    }

    fn expect(&mut self, values: impl IntoIterator<Item = Pending>) {
        let now = self.now();
        for value in values {
            self.overlay.set(value, now);
        }
        self.refresh_view();
    }

    fn request(&mut self, request: Request) {
        if self.source == Source::Daemon && self.requests.send(request).is_err() {
            self.say_error("The connection thread has stopped: restart Resonance");
        }
    }

    fn run_op(&mut self, op: Op) -> Action {
        if self.source == Source::Demo {
            self.say("Demo mode: nothing is saved or loaded");
            return Action::Refused;
        }
        if !self.check_connected() {
            return Action::Refused;
        }
        let revision = self.revision;
        self.request(Request::Run { op, revision });
        Action::Started
    }
}

fn snapshot(state: &DaemonState) -> Snapshot {
    Snapshot {
        preamp_db: state.preamp_db,
        enabled: state.enabled,
        bands: state.bands.clone(),
        effects: state.effects.clone(),
        dither_bits: state.dither_bits,
    }
}

#[cfg(test)]
mod tests;
