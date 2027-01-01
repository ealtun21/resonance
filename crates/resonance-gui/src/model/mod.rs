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
use profiles::{IrRef, Phase, ProfileSummary, SavedProfile, with_causes};
use resonance_ipc::tray::TrayConfig;
use resonance_ipc::{AbSlot, Command, DaemonState, Meters};
use service::{ServiceAction, ServiceEvent, ServiceFailure, ServiceRequest, ServiceSnapshot};
use startup::RunMode;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::mem::Discriminant;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use undo::{Edit, History, Label, Origin, Snapshot, Step};
use worker::{CommandError, DaemonEvent, Flushed, Op, OpOutput, Request};

const STATUS_TTL: Duration = Duration::from_secs(4);
const CLIP_HOLD: Duration = Duration::from_millis(250);
/// Writes of `gui.toml` wait this long, so a window resize is one write.
const PREFS_DELAY: Duration = Duration::from_millis(500);
/// How often the current output is checked for still needing its set-up.
const OUTPUT_CHECK_EVERY: Duration = Duration::from_secs(2);
/// After the user allowed a set-up, it has this long before the button comes back.
const OUTPUT_SETUP_TIME: Duration = Duration::from_secs(30);
/// What Windows reports when the user declines its question (`ERROR_CANCELLED`).
const PROMPT_DECLINED: i32 = 1223;
const NOT_CONNECTED: &str = "The sound engine is not running";
const TEST_RUNNING: &str = "Finish or stop the listening test first";

/// The last snapshot, without its meters.
pub(crate) struct Live {
    raw: DaemonState,
    /// `raw` with the user's unconfirmed edits on top.
    view: DaemonState,
    /// Encoded `view`, to notice real changes cheaply.
    print: Option<Vec<u8>>,
}

/// Where the set-up of the current output stands, while it is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputSetup {
    Needed,
    /// Windows is asking the user.
    Asked,
    /// The user allowed it and Windows runs it; the button comes back at this time if the
    /// output still needs it then.
    Running(Instant),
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

/// What the daemon keeps in an A/B slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotContent {
    /// At start and after a lost connection: the daemon may have kept the sound.
    Unknown,
    Empty,
    Stored,
}

#[derive(Debug)]
struct Slots {
    a: SlotContent,
    b: SlotContent,
    /// Which profile the sound in a slot belongs to, if this run of the GUI stored it.
    origin_a: Option<Origin>,
    origin_b: Option<Origin>,
    /// The sound that went there with it, to tell at quit whether a profile holds it.
    sound_a: Option<ProfileSummary>,
    sound_b: Option<ProfileSummary>,
}

impl Slots {
    const UNKNOWN: Self = Self {
        a: SlotContent::Unknown,
        b: SlotContent::Unknown,
        origin_a: None,
        origin_b: None,
        sound_a: None,
        sound_b: None,
    };

    const fn origin(&self, slot: AbSlot) -> Option<&Origin> {
        match slot {
            AbSlot::A => self.origin_a.as_ref(),
            AbSlot::B => self.origin_b.as_ref(),
        }
    }

    const fn sound(&self, slot: AbSlot) -> Option<&ProfileSummary> {
        match slot {
            AbSlot::A => self.sound_a.as_ref(),
            AbSlot::B => self.sound_b.as_ref(),
        }
    }

    fn set_origin(&mut self, slot: AbSlot, origin: Origin, sound: Option<ProfileSummary>) {
        match slot {
            AbSlot::A => (self.origin_a, self.sound_a) = (Some(origin), sound),
            AbSlot::B => (self.origin_b, self.sound_b) = (Some(origin), sound),
        }
    }

    fn origins(&mut self) -> impl Iterator<Item = &mut Origin> {
        self.origin_a.iter_mut().chain(&mut self.origin_b)
    }

    const fn set(&mut self, slot: AbSlot, content: SlotContent) {
        match slot {
            AbSlot::A => self.a = content,
            AbSlot::B => self.b = content,
        }
    }
}

/// Who the live chain belongs to. While it is not the user's, whatever would edit, save or
/// replace it is refused.
#[derive(Debug)]
enum Hold {
    Free,
    /// A listening test plays its variants.
    Test,
    /// A profile is about to take its place.
    Load,
    /// On the way to the other A/B slot.
    Switch,
    /// The other slot is heard while a key is held.
    Peek(Box<library::Peek>),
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
    seen_preset: SeenPreset,
    /// The profile an own save or load just finished with. The next snapshot may name it, which
    /// is no news. An older daemon goes on naming the one it loaded last.
    just_named: Option<String>,
    /// The profiles the daemon was told to load only so that it names them, each with the
    /// moment until which a snapshot that names it is no news.
    asked: Vec<(String, Instant)>,
    /// A switch to the other slot led to another profile, or the profile got another name. The
    /// daemon is told once it reports the sound of the slot and the file is known: until then
    /// nobody here knows what to load, or what to play over it.
    name_due: bool,
    /// Profile or preset file the chain came from, also after a save or rename.
    current: Option<String>,
    /// The load the chain came from, and how many there were.
    load: u64,
    loads: u64,
    /// The preamp from before the clip guard of Simple mode lowered it, and the load it did
    /// that in. The guard gives back up to there. A preamp set by hand ends it.
    room_from: Option<(f64, u64)>,
    profile_events: Vec<ProfileEvent>,
    slots: Slots,
    hold: Hold,

    service: Option<ServiceSnapshot>,
    service_busy: Option<ServiceAction>,
    /// The last daemon or tray action that failed, until the next one.
    service_failure: Option<ServiceFailure>,
    tray: TrayConfig,
    /// Tray settings the service thread has not written yet.
    tray_saves: usize,
    /// The Windows endpoint of the current output while it still lacks the equalizer.
    unattached: Option<String>,
    output_checked: Option<Instant>,
    output_setup: OutputSetup,
    /// Finds [`Self::unattached`]; a field so that tests can play a Windows with such an output.
    pub(crate) output_probe: fn(&str) -> Option<String>,

    selected: usize,
    lock: Option<AxisLock>,
    history: History,
    dirty: bool,
    /// Whether the sound came with the connection and was not compared with its file yet.
    unsure: bool,
    /// The loads whose profile may be the wrong one to save over. One is what played before the
    /// GUI started, if it differs from the file of the profile the daemon names: the daemon
    /// hears of no undo past a load, and an older one of no save under a new name. The others
    /// are sounds from an A/B slot that this run of the GUI did not store.
    doubtful: Vec<u64>,
    /// Counts edits, so a save only clears `dirty` if nothing changed meanwhile.
    revision: u64,

    dialog: Option<FileDialog>,
    /// Where each kind of file dialog was left in this run.
    folders: HashMap<Discriminant<Purpose>, PathBuf>,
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
            seen_preset: SeenPreset::NotYet,
            just_named: None,
            asked: Vec::new(),
            name_due: false,
            current: None,
            load: 0,
            loads: 0,
            room_from: None,
            profile_events: Vec::new(),
            slots: Slots::UNKNOWN,
            hold: Hold::Free,
            service: None,
            service_busy: None,
            service_failure: None,
            tray: TrayConfig::default(),
            tray_saves: 0,
            unattached: None,
            output_checked: None,
            output_setup: OutputSetup::Needed,
            output_probe: service::endpoint_to_set_up,
            selected: 0,
            lock: None,
            history: History::default(),
            dirty: false,
            doubtful: Vec::new(),
            unsure: false,
            revision: 0,
            dialog: None,
            folders: HashMap::new(),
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
        self.service = Some(ServiceSnapshot::DEMO);
        self.slots = Slots {
            a: SlotContent::Empty,
            b: SlotContent::Empty,
            ..Slots::UNKNOWN
        };
        self.on_state(demo::state());
    }

    fn now(&self) -> Instant {
        Instant::now() + self.skew
    }

    /// Let time pass, for a test outside this module.
    #[cfg(test)]
    pub(crate) fn wait(&mut self, time: Duration) {
        self.skew += time;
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
        // An error stays until the next message. Offline, the lost connection is the news.
        let stays = self.connection.is_connected();
        let over = |(status, until): &mut (Status, Instant)| {
            now >= *until && !(stays && status.kind == StatusKind::Error)
        };
        if self.status.take_if(over).is_some() {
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
        self.check_output(now);
        self.take_changes()
    }

    /// Look again whether the current output still has to be set up, when that is due.
    fn check_output(&mut self, now: Instant) {
        if matches!(self.output_setup, OutputSetup::Running(until) if now >= until) {
            self.output_setup = OutputSetup::Needed;
            self.changes |= Changes::STATUS;
        }
        let due = self
            .output_checked
            .is_none_or(|at| now.saturating_duration_since(at) >= OUTPUT_CHECK_EVERY);
        if !due {
            return;
        }
        self.output_checked = Some(now);
        let output = self
            .state()
            .and_then(|state| state.active_output.as_deref());
        let found = output.and_then(self.output_probe);
        if found != self.unattached {
            self.unattached = found;
            self.output_setup = OutputSetup::Needed;
            self.changes |= Changes::STATUS;
        }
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
                // The slots live in the daemon's memory, gone only if it restarted.
                for slot in [AbSlot::A, AbSlot::B] {
                    self.slots.set(slot, SlotContent::Unknown);
                }
                if matches!(self.hold, Hold::Switch | Hold::Load) {
                    self.hold = Hold::Free;
                }
                // The control being dragged may vanish without ending its gesture.
                self.end_gesture();
                self.changes |= Changes::CONNECTION;
            }
            DaemonEvent::Restarted => self.forget_sounds(),
            DaemonEvent::Disconnected => {
                self.connection = Connection::Disconnected;
                self.overlay.clear();
                // The next daemon may play something else altogether.
                self.forget_sounds();
                self.frame = MeterFrame::default();
                self.frame_print = None;
                self.clip_until = None;
                self.changes |= Changes::CONNECTION | Changes::STATE | Changes::METERS;
            }
            DaemonEvent::Profiles { names, saved } => {
                self.profiles = names;
                self.profiles
                    .sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
                if let Some(saved) = saved {
                    self.saved = saved;
                }
                self.compare_with_saved();
                self.changes |= Changes::PROFILES;
            }
            DaemonEvent::Mappings(mappings) => {
                self.mappings = mappings;
                self.changes |= Changes::MAPPINGS;
            }
            DaemonEvent::CommandFailed { command, error } => {
                self.overlay.clear_set_by(&command);
                self.refresh_view();
                match &command {
                    Command::SetConvolutionIr { path } => {
                        self.say_error(library::file_failure(path, "load", &error));
                    }
                    Command::LoadProfile { name } if self.was_asked(name) => {
                        // The name stays behind, the sound must not: the load was to bring
                        // part of it.
                        if let Some(sound) = self.shown() {
                            self.overlay.clear_chain();
                            self.refresh_view();
                            self.play(sound);
                        }
                    }
                    _ => self.fail("Sound engine", &error),
                }
            }
            DaemonEvent::OpDone {
                op,
                revision,
                result,
            } => {
                self.history.announce(step_label(&op, &result));
                self.on_op_done(op, revision, result);
                self.history.announce(None);
            }
        }
    }

    /// What the user could go back to belongs to a daemon that is gone.
    fn forget_sounds(&mut self) {
        self.history = History::default();
        self.slots = Slots::UNKNOWN;
        self.changes |= Changes::STATE;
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
        let starts_anew = self.starts_anew(&raw);
        self.history
            .announce(raw.current_preset.as_deref().map(loaded_label));
        self.follow_daemon(&raw);
        self.history.announce(None);
        self.unsure |= starts_anew;
        if let Connection::Connected(live) = &mut self.connection {
            live.raw = raw;
        } else {
            self.connection = Connection::Connected(Box::new(Live {
                view: raw.clone(),
                raw,
                print: None,
            }));
            if self.start_failure().is_some() {
                self.service_failure = None;
            }
            let solved = |(status, _): &mut (Status, Instant)| status.text == NOT_CONNECTED;
            if self.status.take_if(solved).is_some() {
                self.changes |= Changes::STATUS;
            }
            self.changes |= Changes::CONNECTION;
            // Which sound plays after the loss is anyone's guess.
            if let Hold::Peek(peek) = &self.hold {
                let before = peek.before.clone();
                self.hold = Hold::Free;
                self.play(before);
            }
        }
        self.refresh_view();
        if self.name_due {
            self.name_profile_to_daemon();
            self.name_due = !self.is_named();
        }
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
        self.compare_with_saved();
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
                    Err(e) => self.service_failed(ServiceFailure::of_action(action, &e)),
                }
            }
            // Silent when it worked: nobody asked, and it may have been running already.
            ServiceEvent::LaunchStarted(result) => {
                if self.service_busy == Some(ServiceAction::Start) {
                    self.service_busy = None;
                }
                if let Err(e) = result {
                    self.service_failed(ServiceFailure::at_launch(&e));
                }
            }
            ServiceEvent::TraySaved(result) => {
                self.tray_saves = self.tray_saves.saturating_sub(1);
                if let Err(e) = result {
                    self.fail("Could not save the tray settings", &e);
                }
            }
            ServiceEvent::OutputSetUp(result) => {
                self.output_setup = OutputSetup::Needed;
                match result {
                    Ok(()) => {
                        self.output_setup = OutputSetup::Running(self.now() + OUTPUT_SETUP_TIME);
                        self.say("Setting up the output: the sound cuts out for a moment");
                    }
                    // Declining is an answer, not a failure.
                    Err(e) if e.raw_os_error() == Some(PROMPT_DECLINED) => {}
                    Err(e) => self.fail("Could not set up the output", &e),
                }
                self.changes |= Changes::STATUS;
            }
        }
        self.changes |= Changes::SERVICE;
    }

    fn service_failed(&mut self, failure: ServiceFailure) {
        eprintln!("GUI: {}", failure.full_text());
        self.say_error(failure.text());
        self.service_failure = Some(failure);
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

    /// The last daemon or tray action, if it failed.
    pub(crate) const fn service_failure(&self) -> Option<&ServiceFailure> {
        self.service_failure.as_ref()
    }

    /// Why the last attempt to start the daemon failed, until it runs.
    pub(crate) fn start_failure(&self) -> Option<&ServiceFailure> {
        self.service_failure()
            .filter(|failure| failure.action == ServiceAction::Start)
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

    /// Whether the sound is known to belong to the current profile.
    pub(crate) fn trusts_profile(&self) -> bool {
        !self.doubtful.contains(&self.load)
    }

    pub(crate) const fn slot_content(&self, slot: AbSlot) -> SlotContent {
        match slot {
            AbSlot::A => self.slots.a,
            AbSlot::B => self.slots.b,
        }
    }

    /// For tests of views: what the other slot holds.
    #[cfg(test)]
    pub(crate) const fn fake_slot(&mut self, content: SlotContent) {
        self.slots
            .set(library::other_slot(self.edited_slot()), content);
    }

    /// The slot the edits belong to.
    pub(crate) const fn edited_slot(&self) -> AbSlot {
        self.prefs.edited_slot
    }

    pub(crate) const fn is_peeking(&self) -> bool {
        matches!(self.hold, Hold::Peek(_))
    }

    /// The slot that is audible: the edited one, or the other one during a peek.
    pub(crate) const fn playing_slot(&self) -> AbSlot {
        match &self.hold {
            Hold::Peek(peek) => peek.slot,
            Hold::Free | Hold::Test | Hold::Load | Hold::Switch => self.edited_slot(),
        }
    }

    // ── Status line ──────────────────────────────────────────────────────────

    /// Show a message for four seconds; an error stays until the next one.
    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Info, text.into());
    }

    pub(crate) fn say_error(&mut self, text: impl Into<String>) {
        self.set_status(StatusKind::Error, text.into());
    }

    /// Take back a message that no longer applies, unless a newer one stands there.
    pub(crate) fn unsay(&mut self, text: &str) {
        let same = |(status, _): &mut (Status, Instant)| status.text == text;
        if self.status.take_if(same).is_some() {
            self.changes |= Changes::STATUS;
        }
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
    pub(crate) fn edit(&mut self, edit: Edit, cmd: Command) {
        self.edit_with(edit, cmd, []);
    }

    fn send_with(&mut self, cmd: Command, expected: impl IntoIterator<Item = Pending>) {
        if self.check_connected() {
            self.request(Request::Send(cmd));
            self.expect(expected);
        }
    }

    fn edit_with(&mut self, edit: Edit, cmd: Command, expected: impl IntoIterator<Item = Pending>) {
        if !self.check_editable() {
            return;
        }
        if let Some(before) = self.shown() {
            self.history.record(self.now(), edit, || before);
        }
        self.touch();
        self.send_with(cmd, expected);
    }

    /// Every edit until [`Self::end_gesture`] is one undo step, such as a drag.
    pub(crate) const fn begin_gesture(&mut self) {
        self.history.begin_gesture();
    }

    pub(crate) fn end_gesture(&mut self) {
        self.history.end_gesture(self.shown().as_ref());
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.connection.is_connected() && self.history.can_undo()
    }

    pub(crate) const fn can_redo(&self) -> bool {
        self.connection.is_connected() && self.history.can_redo()
    }

    pub(crate) fn undo(&mut self) {
        if self.check_editable()
            && let Some(current) = self.shown()
        {
            match self.history.undo(current) {
                Some(Step { label, target }) => {
                    self.step_to(target);
                    self.say(format!("Undone: {label}"));
                }
                None => self.say("Nothing to undo"),
            }
        }
    }

    pub(crate) fn redo(&mut self) {
        if self.check_editable()
            && let Some(current) = self.shown()
        {
            match self.history.redo(current) {
                Some(Step { label, target }) => {
                    self.step_to(target);
                    self.say(format!("Redone: {label}"));
                }
                None => self.say("Nothing to redo"),
            }
        }
    }

    /// Undo or redo to `target`, and select the band that this changes.
    fn step_to(&mut self, target: Snapshot) {
        let bands = self.state().map_or(&[][..], |s| &s.bands);
        let changed = undo::changed_band(bands, &target.bands);
        self.apply_snapshot(target);
        self.selected = changed.unwrap_or(self.selected);
    }

    /// Replace the chain as one undo step of its own. Returns whether there was one to make.
    pub(crate) fn restore(&mut self, label: Label, target: Snapshot) -> bool {
        if self.check_editable()
            && let Some(current) = self.shown()
            && current != target
        {
            self.history.announce(Some(label));
            self.history.record_alone(current);
            self.apply_snapshot(target);
            true
        } else {
            false
        }
    }

    /// The chain as shown, while connected.
    pub(crate) fn chain_snapshot(&mut self) -> Option<Snapshot> {
        self.check_connected().then(|| self.shown()).flatten()
    }

    fn shown(&self) -> Option<Snapshot> {
        let state = self.state()?;
        Some(Snapshot {
            preamp_db: state.preamp_db,
            enabled: state.enabled,
            bands: state.bands.clone(),
            effects: state.effects.clone(),
            dither_bits: state.dither_bits,
            phase: Phase::from_linear(state.phase_mode_linear),
            convolution: match self.overlay.convolution() {
                Some(asked) => asked.clone(),
                None => state.convolution.as_ref().map(IrRef::from),
            },
            slot: self.edited_slot(),
            origin: self.origin(),
        })
    }

    /// Where every sound the user can go back to came from.
    fn origins(&mut self) -> impl Iterator<Item = &mut Origin> {
        self.history.origins().chain(self.slots.origins())
    }

    fn origin(&self) -> Origin {
        Origin {
            load: self.load,
            profile: self.current.clone(),
            dirty: self.dirty,
        }
    }

    fn apply_snapshot(&mut self, target: Snapshot) {
        self.touch();
        let other_load = target.origin.load != self.load;
        self.return_to(&target.origin);
        self.edit_in(target.slot);
        // The daemon hears of the way back at once: it may outlive this program.
        match self.file_to_name().filter(|_| other_load) {
            Some((name, file)) => self.load_to_name(name, file, target),
            None => self.play(target),
        }
    }

    /// Make a chain audible without counting it as an edit.
    fn play(&mut self, target: Snapshot) {
        if let Some(shown) = self.shown() {
            self.play_over(target, shown);
        }
    }

    /// Like [`Self::play`], for a daemon that will be playing `shown` by then.
    fn play_over(&mut self, target: Snapshot, shown: Snapshot) {
        // `ApplyState` rebuilds the chain with the impulse response loaded at that moment, so
        // that one comes first and the chain is rebuilt only once.
        if target.convolution != shown.convolution {
            self.play_convolution(target.convolution, shown.convolution);
        }
        let Snapshot {
            preamp_db,
            enabled,
            bands,
            effects,
            dither_bits,
            phase,
            convolution: _,
            slot: _,
            origin: _,
        } = target;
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
        // `ApplyState` leaves these alone.
        if dither_bits != shown.dither_bits {
            self.send_with(
                Command::SetDither { bits: dither_bits },
                [Pending::Dither(dither_bits)],
            );
        }
        if phase != shown.phase {
            let linear = phase == Phase::Linear;
            self.send_with(Command::SetPhaseMode { linear }, [Pending::Phase(phase)]);
        }
    }

    fn play_convolution(&mut self, target: Option<IrRef>, shown: Option<IrRef>) {
        match &target {
            None => self.send(Command::ClearConvolutionIr),
            Some(IrRef { path, enabled }) => {
                let loaded = shown.filter(|ir| ir.path == *path);
                if loaded.is_none() {
                    self.send(Command::SetConvolutionIr { path: path.clone() });
                }
                // A fresh one starts enabled.
                if loaded.is_none_or(|ir| ir.enabled) != *enabled {
                    self.send(Command::SetConvolutionEnabled { enabled: *enabled });
                }
            }
        }
        self.expect([Pending::Convolution(target)]);
    }

    /// Have the daemon name the profile the sound belongs to, after a slot led to another one
    /// and before the program exits. The next run of the GUI has only its word, and the daemon
    /// keeps it when it starts again.
    pub(super) fn name_profile_to_daemon(&mut self) {
        if let (Some((name, file)), Some(shown)) = (self.file_to_name(), self.shown()) {
            self.load_to_name(name, file, shown);
        }
    }

    /// The profile the sound belongs to and its file, if the daemon names another one and can
    /// be told.
    fn file_to_name(&self) -> Option<(String, ProfileSummary)> {
        if !matches!(self.hold, Hold::Free)
            || !self.connection.is_connected()
            || !self.trusts_profile()
            || self.is_named()
        {
            return None;
        }
        let name = self.current.clone()?;
        match self.saved.get(&name)? {
            SavedProfile::Ready(file) => Some((name, file.clone())),
            SavedProfile::Unreadable { .. } => None,
        }
    }

    /// Whether the daemon names the profile the sound belongs to, or will once it has done
    /// what it was asked.
    fn is_named(&self) -> bool {
        let named = match self.asked.last() {
            Some((name, _)) => SeenPreset::Seen(Some(name.clone())),
            None => self.seen_preset.clone(),
        };
        named == SeenPreset::Seen(self.current.clone())
    }

    /// Have the daemon name `name` and play `sound`. It names a profile only when it loads
    /// one, so the file comes first and what `sound` has otherwise right after.
    fn load_to_name(&mut self, name: String, file: ProfileSummary, sound: Snapshot) {
        let until = self.now() + pending::TIMEOUT;
        self.asked.push((name.clone(), until));
        self.send(Command::LoadProfile { name });
        self.expect([
            Pending::Preamp(sound.preamp_db),
            Pending::Power(sound.enabled),
            Pending::Bands(sound.bands.clone()),
            Pending::Effects(sound.effects.clone()),
            Pending::Dither(sound.dither_bits),
            Pending::Phase(sound.phase),
            Pending::Convolution(sound.convolution.clone()),
        ]);
        if file != ProfileSummary::from(sound.clone()) {
            let loaded = Snapshot {
                dither_bits: file.dither_bits,
                phase: file.phase,
                convolution: file.convolution,
                ..sound.clone()
            };
            self.play_over(sound, loaded);
        }
    }

    /// Whether the failed load of `name` was one of [`Self::load_to_name`], which is forgotten.
    fn was_asked(&mut self, name: &str) -> bool {
        let before = self.asked.len();
        self.asked.retain(|(asked, _)| asked != name);
        self.asked.len() != before
    }

    /// From now on the edits belong to `slot`.
    fn edit_in(&mut self, slot: AbSlot) {
        self.update_prefs(|prefs| prefs.edited_slot = slot);
    }

    /// The chain is about to differ from what is saved, as far as is known.
    const fn touch(&mut self) {
        self.dirty = true;
        self.revision += 1;
        self.changes = Changes::union(self.changes, Changes::STATE);
    }

    /// Whether the live chain is the user's to change, save or replace. Says why not.
    fn check_editable(&mut self) -> bool {
        let reason = match self.hold {
            Hold::Free => return self.check_connected(),
            Hold::Test => TEST_RUNNING,
            Hold::Load => "Still loading a profile: try again",
            Hold::Switch => "Still switching slots: try again",
            Hold::Peek(_) => "Let go of Space first",
        };
        self.say_error(reason);
        false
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
        let mut values = values.into_iter().peekable();
        // The shown sound is not the new one yet: comparing it would say that nothing changed.
        if values.peek().is_none() {
            return;
        }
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
        let ready = if op.uses_live_chain() {
            self.check_editable()
        } else {
            self.check_connected()
        };
        if !ready {
            return Action::Refused;
        }
        let revision = self.revision;
        if op.loads_profile() {
            self.hold = Hold::Load;
        }
        self.request(Request::Run { op, revision });
        Action::Started
    }
}

fn loaded_label(name: &str) -> Label {
    // A preset file goes by its whole path.
    let name = Path::new(name)
        .file_name()
        .map_or(name.into(), OsStr::to_string_lossy);
    format!("loaded profile {name}").into()
}

/// What the undo step of an operation is called, if it makes one.
fn step_label(op: &Op, result: &Result<OpOutput, CommandError>) -> Option<Label> {
    match op {
        Op::Load { name, .. }
        | Op::MapDevice { profile: name, .. }
        | Op::Import { path: name, .. } => Some(loaded_label(match result {
            Ok(OpOutput::Imported(stored)) => stored,
            Ok(OpOutput::Done) | Err(_) => name,
        })),
        Op::RecallSlot { .. } => Some("A/B switch".into()),
        Op::Save { .. }
        | Op::Rename { .. }
        | Op::Duplicate { .. }
        | Op::Delete { .. }
        | Op::ExportLive { .. }
        | Op::ExportSaved { .. }
        | Op::StoreSlot { .. } => None,
    }
}

#[cfg(test)]
mod tests;
