//! One run of the program: the daemon model, the reference model and the glue between
//! them. The UI owns one [`Session`], feeds it every [`AppEvent`] and a tick, makes its
//! changes through it, and redraws what [`Session::settle`] reports afterwards.

use super::actions::Switch;
use super::browser::Purpose;
use super::event::{AppEvent, Changes};
use super::library::ProfileEvent;
use super::pending::Pending;
use super::prefs::{Page, UiMode};
use super::profiles::{ProfileName, with_causes};
use super::reference::{DemoView, RefError, RefEvent, RefUpdate, ReferenceModel};
use super::startup::RunMode;
use super::tone::{
    self, Choice, EditPhase, ListeningTest, StartingPoint, ToneSlot, ToneValues, Variant,
};
use super::undo::Snapshot;
use super::{Connection, Model};
use async_channel::Sender as EventSender;
use resonance_ipc::Command;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::{Duration, Instant};

const MODE_ENV: &str = "RESONANCE_MODE";
const PAGE_ENV: &str = "RESONANCE_PAGE";
const THEME_ENV: &str = "RESONANCE_THEME";
const DEMO_REF_ENV: &str = "RESONANCE_DEMO_REF";
/// The reference state is written at most this often, and only when it changed.
const SAVE_EVERY: Duration = Duration::from_secs(5);
const TEST_RUNNING: &str = "Finish or stop the listening test first";

/// Values the environment forces for one run, for screenshots. A run with any of them
/// never writes `gui.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Forced {
    pub(crate) mode: Option<UiMode>,
    pub(crate) page: Option<Page>,
    /// A theme name as typed; the theme module resolves it.
    pub(crate) theme: Option<String>,
}

impl Forced {
    fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        Self::from_vars(var(MODE_ENV), var(PAGE_ENV), var(THEME_ENV))
    }

    fn from_vars(mode: Option<String>, page: Option<String>, theme: Option<String>) -> Self {
        Self {
            mode: named(MODE_ENV, mode, "simple, advanced"),
            page: named(PAGE_ENV, page, "equalize, effects, mixer, presets, setup"),
            theme,
        }
    }

    const fn is_empty(&self) -> bool {
        self.mode.is_none() && self.page.is_none() && self.theme.is_none()
    }
}

/// A value by the name it has in `gui.toml`, so the hooks and the file agree.
fn named<T: DeserializeOwned>(var: &str, value: Option<String>, expected: &str) -> Option<T> {
    let value = value?;
    let parsed = toml::Value::String(value.to_ascii_lowercase())
        .try_into()
        .ok();
    if parsed.is_none() {
        eprintln!("GUI: {var}={value} is not one of: {expected}");
    }
    parsed
}

/// How a session starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Startup {
    pub(crate) run: RunMode,
    pub(crate) forced: Forced,
    /// `RESONANCE_DEMO_REF`: the first local curve becomes the measurement.
    pub(crate) demo_reference: Option<DemoView>,
}

impl Startup {
    /// What the dev hooks ask for.
    pub(crate) fn from_env() -> Self {
        Self {
            run: RunMode::from_env(),
            forced: Forced::from_env(),
            demo_reference: std::env::var(DEMO_REF_ENV)
                .ok()
                .map(|value| DemoView::from_env_value(&value)),
        }
    }
}

struct TestRun {
    test: ListeningTest,
    /// The chain before the test: where undo leads once the result is kept.
    before: Snapshot,
    playing: Variant,
}

pub(crate) struct Session {
    /// The daemon side. Its events, tick and change flags belong to the session: never
    /// call `apply_event`, `tick`, `take_changes`, `take_profile_events`,
    /// `take_picked_file` or `flush_prefs` on it from a view.
    pub(crate) model: Model,
    reference: ReferenceModel,
    /// Changes made through the session that the model does not know about.
    pending: Changes,
    test: Option<TestRun>,
    /// Whether the reference layer knows which profile was loaded before the GUI started.
    profile_baseline: bool,
    last_save: Instant,
    save_failed: bool,
    /// Keeps the request channels of a model without worker threads open.
    #[cfg(test)]
    workers: Option<super::Workers>,
}

impl Session {
    /// Load the settings and start the background threads, which report on `events`.
    pub(crate) fn start(startup: &Startup, events: &EventSender<AppEvent>) -> Self {
        let model = Model::start(startup.run, events);
        let emit = {
            let events = events.clone();
            move |event| {
                // Fails only once the UI is gone, and then nobody is left to tell.
                let _closed = events.send_blocking(AppEvent::Reference(event));
            }
        };
        let (reference, problem) = match startup.run {
            RunMode::Demo => {
                let mut reference = ReferenceModel::in_memory(emit);
                reference.apply_demo();
                (reference, None)
            }
            RunMode::Normal | RunMode::NoAutostart => {
                ReferenceModel::open(ReferenceModel::default_path(), emit)
            }
        };
        let mut session = Self::assemble(model, reference);
        if let Some(problem) = problem {
            session.model.say_error(with_causes(&problem));
        }
        session.import_legacy();
        if startup.run != RunMode::Demo {
            let started = session.reference.start_downloader();
            session.report(started);
        }
        if let Some(view) = startup.demo_reference {
            let shown = session.reference.apply_demo_reference(view);
            session.report(shown);
        }
        session.force(&startup.forced);
        session
    }

    fn assemble(model: Model, reference: ReferenceModel) -> Self {
        let last_save = model.now();
        Self {
            model,
            reference,
            pending: Changes::NONE,
            test: None,
            profile_baseline: false,
            last_save,
            save_failed: false,
            #[cfg(test)]
            workers: None,
        }
    }

    /// Take over the reference state the previous GUI kept, on the run that imports it.
    fn import_legacy(&mut self) {
        let Some(json) = self.model.take_legacy_reference() else {
            return;
        };
        if !self.reference.needs_import() {
            return;
        }
        if let Err(e) = self.reference.import_legacy(&json) {
            self.model.say_error(with_causes(&e));
        } else if let Err(e) = self.reference.save() {
            // `gui.toml` marks the import as done, so without the result it must not exist.
            self.model.prefs_path = None;
            self.model.say_error(with_causes(&e));
        }
    }

    fn force(&mut self, forced: &Forced) {
        if forced.is_empty() {
            return;
        }
        // A forced look must not become the saved one.
        self.model.prefs_path = None;
        self.model.prefs_due = None;
        let prefs = &mut self.model.prefs;
        prefs.ui_mode = forced.mode.unwrap_or(prefs.ui_mode);
        prefs.last_page = forced.page.unwrap_or(prefs.last_page);
        if let Some(theme) = &forced.theme {
            prefs.theme.clone_from(theme);
        }
    }

    // ── Mode and page ────────────────────────────────────────────────────────

    pub(crate) const fn mode(&self) -> UiMode {
        self.model.prefs().ui_mode
    }

    pub(crate) fn set_mode(&mut self, mode: UiMode) {
        self.model.update_prefs(|prefs| prefs.ui_mode = mode);
    }

    /// The page on screen; it is also the one the next start opens.
    pub(crate) const fn page(&self) -> Page {
        self.model.prefs().last_page
    }

    pub(crate) fn go_to(&mut self, page: Page) {
        self.model.update_prefs(|prefs| prefs.last_page = page);
    }

    // ── Events and time ──────────────────────────────────────────────────────

    /// Take in one background event. [`Self::settle`] says what to re-render.
    pub(crate) fn apply_event(&mut self, event: AppEvent) {
        let fresh = match event {
            AppEvent::Reference(event) => {
                self.on_reference(event);
                Changes::NONE
            }
            event @ (AppEvent::Daemon(_) | AppEvent::Service(_) | AppEvent::Files(_)) => {
                self.model.apply_event(event)
            }
        };
        self.absorb(fresh);
    }

    /// Expire timed things and save the reference state when due. Call about every 100 ms.
    pub(crate) fn tick(&mut self) {
        let fresh = self.model.tick();
        if self.model.now().saturating_duration_since(self.last_save) >= SAVE_EVERY {
            self.save_reference();
        }
        self.absorb(fresh);
    }

    /// What changed since the last call. Call it once after every batch of events and
    /// after every change a view makes.
    pub(crate) fn settle(&mut self) -> Changes {
        self.absorb(Changes::NONE);
        std::mem::take(&mut self.pending)
    }

    /// Note what the model changed and run the glue that follows from it.
    fn absorb(&mut self, fresh: Changes) {
        let fresh = fresh | self.model.take_changes();
        self.pending |= fresh;
        if fresh.contains(Changes::CONNECTION) {
            self.on_connection();
        }
        if fresh.contains(Changes::PROFILE_EVENTS) {
            self.on_profile_events();
        }
        if fresh.contains(Changes::FILES) {
            self.on_picked_file();
        }
        // The glue may have said or changed something itself.
        self.pending |= self.model.take_changes();
    }

    /// Before the program exits: end a running listening test, write the reference state
    /// and the settings.
    pub(crate) fn shutdown(&mut self) {
        self.stop_listening_test();
        if let Err(e) = self.reference.save() {
            eprintln!("GUI: reference state not saved: {}", with_causes(&e));
        }
        self.model.flush_prefs();
    }

    /// Resolves once the commands and tray settings sent so far have left the program. The
    /// quit hook awaits it after [`Self::shutdown`]; gpui ends that wait after 200 ms.
    pub(crate) fn flush(&self) -> impl Future<Output = ()> + use<> {
        let waits = self.model.flush();
        async move {
            for done in waits {
                let _closed = done.recv().await;
            }
        }
    }

    fn save_reference(&mut self) {
        self.last_save = self.model.now();
        match self.reference.save() {
            Ok(()) => self.save_failed = false,
            // Said once, not on every retry.
            Err(e) if !self.save_failed => {
                self.save_failed = true;
                self.model.say_error(with_causes(&e));
            }
            Err(_) => {}
        }
    }

    fn on_connection(&mut self) {
        match self.model.connection() {
            Connection::Connected(_) => {
                if !self.profile_baseline {
                    self.profile_baseline = true;
                    let loaded = self.model.current.as_deref().map(daemon_name);
                    self.reference.on_profile_changed(loaded.as_deref());
                }
            }
            // The daemon that played the test is gone: nothing to put back.
            Connection::Disconnected => {
                if self.test.take().is_some() {
                    self.pending |= Changes::STATE;
                }
            }
            Connection::Connecting | Connection::Reconnecting(_) => {}
        }
    }

    // ── Reference ────────────────────────────────────────────────────────────

    pub(crate) const fn reference(&self) -> &ReferenceModel {
        &self.reference
    }

    /// For changes to the reference model; views that show it are redrawn afterwards.
    pub(crate) fn reference_mut(&mut self) -> &mut ReferenceModel {
        self.pending |= Changes::REFERENCE;
        &mut self.reference
    }

    /// Both models at once, for calls that take one and read the other.
    pub(crate) fn parts(&mut self) -> (&mut Model, &mut ReferenceModel) {
        self.pending |= Changes::REFERENCE;
        (&mut self.model, &mut self.reference)
    }

    /// Show a failed reference action in the status line; passes the value of a good one on.
    pub(crate) fn report<T>(&mut self, result: Result<T, RefError>) -> Option<T> {
        result
            .map_err(|e| self.model.say_error(failure_text(&e)))
            .ok()
    }

    fn on_reference(&mut self, event: RefEvent) {
        self.pending |= Changes::REFERENCE;
        match self.reference.handle(event, self.model.state()) {
            None | Some(RefUpdate::Changed) => {}
            Some(RefUpdate::MeasurementLoaded { name }) => {
                self.model.mark_measurement_changed();
                self.model.say(format!("loaded {name}"));
            }
            Some(RefUpdate::TargetAdded { name }) => {
                self.model.say(format!("added target: {name}"));
            }
            Some(RefUpdate::Fitted { command, bands }) => {
                self.replace_chain(command);
                self.model.say(format!("Auto-EQ: fitted {bands} bands"));
            }
            Some(RefUpdate::NothingToCorrect) => self.model.say("Auto-EQ: nothing to correct"),
            Some(RefUpdate::Failed(e)) => self.model.say_error(failure_text(&e)),
        }
    }

    /// Start an Auto-EQ fit; the result arrives as an event and becomes one undo step.
    pub(crate) fn auto_eq(&mut self) {
        let started = self.reference_mut().auto_eq();
        if self.report(started).is_some() {
            self.model.say("Auto-EQ: fitting…");
        }
    }

    /// Show a local curve file as the measurement.
    pub(crate) fn load_measurement(&mut self, path: &Path) {
        let loaded = self.reference_mut().load_measurement(path);
        if self.report(loaded).is_some() {
            self.model.mark_measurement_changed();
        }
    }

    pub(crate) fn clear_measurement(&mut self) {
        self.reference_mut().clear_measurement();
        self.model.mark_measurement_changed();
    }

    /// Add a curve file to the target library and select it.
    pub(crate) fn import_target(&mut self, path: &Path) {
        let imported = self.reference_mut().import_target(path);
        if let Some(name) = self.report(imported) {
            self.model.say(format!("added target: {name}"));
        }
    }

    /// Save measurement plus EQ as a target. A blank name gets the suggested one.
    pub(crate) fn capture_result(&mut self, name: &str) {
        let Some(state) = self.model.state() else {
            self.model.say_error(failure_text(&RefError::NotConnected));
            return;
        };
        let captured = self
            .reference
            .capture_result(&state.bands, state.sample_rate, name);
        self.pending |= Changes::REFERENCE;
        if let Some(name) = self.report(captured) {
            self.model.say(format!("captured EQ'd target: {name}"));
        }
    }

    fn on_profile_events(&mut self) {
        let mut events = self.model.take_profile_events();
        // A save keeps the measurement with its profile; a switch handled first would
        // have dropped that measurement already.
        events.sort_by_key(|event| !matches!(event, ProfileEvent::Saved { .. }));
        for event in events {
            match event {
                ProfileEvent::Saved { name } => {
                    self.reference.on_profile_saved(&daemon_name(&name));
                }
                ProfileEvent::Renamed { from, to } => self
                    .reference
                    .on_profile_renamed(&daemon_name(&from), &daemon_name(&to)),
                ProfileEvent::Duplicated { from, to } => self
                    .reference
                    .on_profile_duplicated(&daemon_name(&from), &daemon_name(&to)),
                ProfileEvent::Deleted { name } => {
                    self.reference.on_profile_deleted(&daemon_name(&name));
                }
                ProfileEvent::Activated { name } => {
                    self.reference.on_profile_changed(Some(&daemon_name(&name)));
                }
            }
        }
        self.pending |= Changes::REFERENCE;
    }

    fn on_picked_file(&mut self) {
        let Some((purpose, path)) = self.model.take_picked_file() else {
            return;
        };
        match purpose {
            Purpose::LoadMeasurement => self.load_measurement(&path),
            Purpose::ImportTarget => self.import_target(&path),
            // The model loads these itself.
            Purpose::LoadPreset | Purpose::LoadIr | Purpose::Export(_) => {}
        }
    }

    // ── Chain edits that span the models ─────────────────────────────────────

    /// Send a command that replaces the chain as one undo step of its own.
    fn replace_chain(&mut self, command: Command) {
        let Some(current) = self.model.chain_snapshot() else {
            return;
        };
        match chain_of(command, current.dither_bits) {
            Ok(target) => self.model.restore(target),
            Err(other) => {
                self.model.begin_gesture();
                self.model.edit(other);
                self.model.end_gesture();
            }
        }
    }

    // ── Tone sliders ─────────────────────────────────────────────────────────

    /// The eight "Tune by ear" values of the chain as shown; all zero while disconnected.
    pub(crate) fn tone(&self) -> ToneValues {
        ToneValues::read(self.model.state().map_or(&[], |state| &state.bands))
    }

    /// Move one tone slider. A drag sends `Live` edits between `model.begin_gesture()` and
    /// `model.end_gesture()` and one `Commit` at its end; buttons and keys send `Commit`.
    pub(crate) fn set_tone(&mut self, slot: ToneSlot, db: f64, phase: EditPhase) {
        if self.refuse_during_test() {
            return;
        }
        let Some(state) = self.model.state() else {
            return;
        };
        let Some(command) = tone::set_slot(state, slot, db, phase) else {
            return;
        };
        // Shown at once, so the next edit of a drag starts from this one.
        let bands = match &command {
            Command::ApplyState { bands, .. } => Some(bands.clone()),
            Command::SetBand {
                index,
                freq,
                gain_db,
                q,
            } => {
                let mut bands = state.bands.clone();
                if let Some(band) = bands.get_mut(*index) {
                    (band.freq, band.gain_db, band.q) = (*freq, *gain_db, *q);
                }
                Some(bands)
            }
            _ => None,
        };
        self.model.edit_with(command, bands.map(Pending::Bands));
    }

    /// Set all eight sliders to a starting point, as one undo step.
    pub(crate) fn use_starting_point(&mut self, point: StartingPoint) {
        if self.refuse_during_test() {
            return;
        }
        if let Some(command) = self.model.state().map(|state| point.command(state)) {
            self.replace_chain(command);
        }
    }

    fn refuse_during_test(&mut self) -> bool {
        let running = self.test.is_some();
        if running {
            self.model.say_error(TEST_RUNNING);
        }
        running
    }

    // ── Listening test ───────────────────────────────────────────────────────
    // While a test runs the chain belongs to it: whatever else edits the chain is
    // overwritten when the test ends.

    pub(crate) fn listening_test(&self) -> Option<&ListeningTest> {
        self.test.as_ref().map(|run| &run.test)
    }

    /// The variant that is audible now.
    pub(crate) fn playing(&self) -> Option<Variant> {
        self.test.as_ref().map(|run| run.playing)
    }

    /// Start a test and play variant A of its first round.
    pub(crate) fn start_listening_test(&mut self) {
        if self.test.is_some() {
            return;
        }
        // With the power off both variants sound the same.
        self.model.set_power(Switch::On);
        let Some(before) = self.model.chain_snapshot() else {
            return;
        };
        let Some(test) = self.model.state().map(ListeningTest::start) else {
            return;
        };
        self.test = Some(TestRun {
            test,
            before,
            playing: Variant::A,
        });
        self.play_variant(Variant::A);
    }

    /// Make a variant of the current round audible. Not an undo step.
    pub(crate) fn play_variant(&mut self, variant: Variant) {
        let Some(run) = &mut self.test else {
            return;
        };
        run.playing = variant;
        let command = run.test.variant_state(variant);
        self.model.send(command);
        self.pending |= Changes::STATE;
    }

    /// Answer the current round and play variant A of the next one, or the result once
    /// [`ListeningTest::progress`] is finished.
    pub(crate) fn answer(&mut self, choice: Choice) {
        if let Some(run) = &mut self.test {
            run.test.choose(choice);
            self.play_variant(Variant::A);
        }
    }

    /// Start over from the chain before the test.
    pub(crate) fn redo_listening_test(&mut self) {
        if let Some(run) = self.test.take() {
            self.test = Some(TestRun {
                test: run.test.redo(),
                ..run
            });
            self.play_variant(Variant::A);
        }
    }

    /// Keep the result. One undo step leads back to the chain before the test.
    pub(crate) fn apply_listening_test(&mut self) {
        let Some(run) = self.test.take() else {
            return;
        };
        self.pending |= Changes::STATE;
        if self.model.chain_snapshot().is_none() {
            return;
        }
        match chain_of(run.test.apply(), run.before.dither_bits) {
            Ok(result) if result != run.before => {
                // Not `restore`: that would undo to the last variant played.
                self.model.history.record_alone(run.before);
                self.model.apply_snapshot(result);
            }
            Ok(_) | Err(_) => self.model.send(run.test.discard()),
        }
    }

    /// End the test and put back the chain from before it. Not an undo step.
    pub(crate) fn stop_listening_test(&mut self) {
        if let Some(run) = self.test.take() {
            self.model.send(run.test.discard());
            self.pending |= Changes::STATE;
        }
    }
}

/// A profile name the way the daemon cleans it, which is the key the reference layer
/// stores a profile's measurement under.
fn daemon_name(name: &str) -> String {
    ProfileName::parse(name).map_or_else(|_| name.to_owned(), |name| name.to_string())
}

/// The chain a whole-chain command leads to, or the command back if it is another kind.
fn chain_of(command: Command, dither_bits: Option<u32>) -> Result<Snapshot, Command> {
    match command {
        Command::ApplyState {
            preamp_db,
            enabled,
            bands,
            effects,
        } => Ok(Snapshot {
            preamp_db,
            enabled,
            bands,
            effects,
            dither_bits,
        }),
        other => Err(other),
    }
}

/// The downloader words its own failures ("fetch failed: …"); the rest speak for themselves.
fn failure_text(error: &RefError) -> String {
    if let RefError::Download { detail } = error
        && !detail.is_empty()
    {
        detail.clone()
    } else {
        with_causes(error)
    }
}

#[cfg(test)]
impl Session {
    /// For tests: not connected, no threads. The test plays the daemon through
    /// [`Session::apply_event`], or connects with [`Session::connect`].
    pub(crate) fn offline() -> Self {
        Self::without_workers(super::Source::Daemon, ReferenceModel::in_memory(|_| {}))
    }

    /// For tests: connected to the sample data of demo mode, where edits apply at once.
    /// No threads.
    pub(crate) fn sample() -> Self {
        let mut session =
            Self::without_workers(super::Source::Demo, ReferenceModel::in_memory(|_| {}));
        session.model.load_demo();
        session.settle();
        session
    }

    /// Open the file dialog on `dir` instead of a library folder, and list it.
    pub(crate) fn open_files_at(&mut self, purpose: Purpose, dir: &Path) {
        let dialog = {
            let jobs = self.model.file_jobs.clone();
            let missing = super::browser::Missing::UseParent;
            super::browser::FileDialog::open_at(
                jobs,
                purpose,
                "name".to_owned(),
                dir.to_owned(),
                missing,
            )
        };
        self.model.dialog = Some(dialog);
        self.model.changes |= Changes::FILES;
        self.run_file_jobs();
    }

    /// Do the file thread's queued work here.
    pub(crate) fn run_file_jobs(&mut self) {
        while let Some(job) = self
            .workers
            .as_ref()
            .and_then(|workers| workers.files.try_recv().ok())
        {
            self.apply_event(AppEvent::Files(super::browser::run_job(job)));
        }
    }

    fn without_workers(source: super::Source, reference: ReferenceModel) -> Self {
        let (model, workers) = Model::new(source, super::prefs::Loaded::default(), None);
        let mut session = Self::assemble(model, reference);
        session.workers = Some(workers);
        session
    }

    /// The commands sent to the daemon since the last call.
    pub(crate) fn sent(&mut self) -> Vec<resonance_ipc::Command> {
        let workers = self.workers.as_ref().expect("a session without threads");
        workers
            .requests
            .try_iter()
            .filter_map(|request| match request {
                super::worker::Request::Send(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    /// The daemon answers with `state`.
    pub(crate) fn connect(&mut self, state: resonance_ipc::DaemonState) {
        let event = super::worker::DaemonEvent::State(Box::new(state));
        self.apply_event(AppEvent::Daemon(event));
    }
}

#[cfg(test)]
mod tests;
