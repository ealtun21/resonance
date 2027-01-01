//! One run of the program: the daemon model, the reference model and the glue between
//! them. The UI owns one [`Session`], feeds it every [`AppEvent`] and a tick, makes its
//! changes through it, and redraws what [`Session::settle`] reports afterwards.

use super::actions::{self, Switch};
use super::browser::Purpose;
use super::event::{AppEvent, Changes};
use super::format;
use super::labels::MODIFIER;
use super::library::{Action, ProfileEvent};
use super::pending::Pending;
use super::prefs::{Page, ProfileReference, UiMode, ZoomStep};
use super::profiles::{ProfileName, with_causes};
use super::reference::{
    DemoView, DownloadOutcome, RefError, RefEvent, RefUpdate, ReferenceModel, Selection, TuneStage,
};
use super::startup::RunMode;
use super::tone::{
    self, Choice, EditPhase, ListeningTest, StartingPoint, TestProgress, ToneSlot, ToneValues,
    Variant,
};
use super::undo::{Dial, Edit, Label, Snapshot};
use super::worker::DaemonEvent;
use super::{Connection, Hold, Model};
use async_channel::Sender as EventSender;
use resonance_ipc::{BandState, Command, DaemonState, EffectsState, FxEffectId};
use serde::de::DeserializeOwned;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

/// Two preamps this close are the same one: the guard works in steps of 0.1 dB.
const SAME_PREAMP_DB: f64 = 0.005;

/// A sound that can clip, as computed from its equalizer and effects. The lamp in the status
/// bar tells what the daemon measured; this tells what the settings allow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ClipRisk {
    /// How far over full scale the loudest tone it can make of a full-scale signal is.
    pub(crate) over_db: f64,
    /// The preamp that brings that tone down to full scale.
    pub(crate) preamp_db: f64,
}

const MODE_ENV: &str = "RESONANCE_MODE";
const PAGE_ENV: &str = "RESONANCE_PAGE";
const THEME_ENV: &str = "RESONANCE_THEME";
const DEMO_REF_ENV: &str = "RESONANCE_DEMO_REF";
/// The reference state is written at most this often, and only when it changed.
const SAVE_EVERY: Duration = Duration::from_secs(5);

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
    /// `None` while a result waits for the user to come back to it: the sound is the one from
    /// before, and the chain is free.
    playing: Option<Variant>,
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
    /// The chain from before a test the connection was lost in. The daemon may still play
    /// the variant, or bring it back when it restarts.
    put_back: Option<Snapshot>,
    /// A load asked for here whose sound the daemon has not reported yet.
    opened: Option<u64>,
    /// The measurement and target seen last. Another one on screen is a choice of the user,
    /// which the current profile remembers.
    selection: Selection,
    /// The load whose selection is on screen, and those of the loads undo can go back to.
    measured_load: u64,
    left_selections: HashMap<u64, Selection>,
    /// Whether the profile the daemon had when the GUI started got to show what it remembers.
    profile_baseline: bool,
    /// The profiles that were told to remember something that is gone: said once each.
    told_gone: HashSet<String>,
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
        // What the start itself put on screen is nobody's choice.
        session.selection = session.reference.selection();
        session
    }

    fn assemble(model: Model, reference: ReferenceModel) -> Self {
        let last_save = model.now();
        Self {
            model,
            pending: Changes::NONE,
            test: None,
            put_back: None,
            opened: None,
            selection: reference.selection(),
            measured_load: 0,
            left_selections: HashMap::new(),
            profile_baseline: false,
            told_gone: HashSet::new(),
            reference,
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

    /// Make the interface larger or smaller, and say how large it is now.
    pub(crate) fn zoom(&mut self, step: ZoomStep) {
        let zoom = self.model.prefs().zoom.stepped(step);
        self.model.update_prefs(|prefs| prefs.zoom = zoom);
        self.model
            .say(format!("Interface size {} %", zoom.percent()));
    }

    /// The page on screen; it is also the one the next start opens.
    pub(crate) const fn page(&self) -> Page {
        self.model.prefs().last_page
    }

    pub(crate) fn go_to(&mut self, page: Page) {
        // A slider that is being dragged goes with its page and reports no end.
        self.model.end_gesture();
        self.model.update_prefs(|prefs| prefs.last_page = page);
    }

    // ── Events and time ──────────────────────────────────────────────────────

    /// Take in one background event. [`Self::settle`] says what to re-render.
    pub(crate) fn apply_event(&mut self, event: AppEvent) {
        let opened = matches!(
            &event,
            AppEvent::Daemon(DaemonEvent::OpDone { op, result: Ok(_), .. }) if op.loads_profile()
        );
        let heard = matches!(&event, AppEvent::Daemon(DaemonEvent::State(_)));
        self.apply(event);
        if opened {
            self.opened = Some(self.model.load);
        } else if heard && self.opened.take() == Some(self.model.load) {
            // The first state after the load is its sound.
            self.make_room_after_load();
            self.absorb(Changes::NONE);
        }
    }

    fn apply(&mut self, event: AppEvent) {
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
        // First: after a loss it tells whether something else was loaded meanwhile.
        if fresh.contains(Changes::PROFILE_EVENTS) {
            self.on_profile_events();
        }
        if fresh.contains(Changes::CONNECTION) {
            self.on_connection();
        }
        if fresh.contains(Changes::FILES) {
            self.on_picked_file();
        }
        if !self.profile_baseline
            && let Some(profile) = self.model.current_profile().map(daemon_name)
        {
            // Only now the library confirms the profile the daemon had at the start. Without
            // anything remembered for it, what the last run showed stays.
            self.profile_baseline = true;
            if self.model.prefs().profile_reference.contains_key(&profile) {
                self.show_remembered(&profile);
                self.selection = self.reference.selection();
                self.pending |= Changes::REFERENCE;
            }
        }
        if self.pending.contains(Changes::REFERENCE) {
            self.remember_selection();
        }
        // The glue may have said or changed something itself.
        self.pending |= self.model.take_changes();
    }

    /// Before the program exits: end a peek or a running listening test, write the reference
    /// state and the settings.
    pub(crate) fn shutdown(&mut self) {
        // Refused only when there is no peek or no daemon to end it.
        let _ended = self.model.end_peek();
        self.stop_listening_test();
        self.model.name_profile_to_daemon();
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
                if let Some(before) = self.put_back.take() {
                    self.model.play(before);
                    self.model
                        .say("The listening test ended: the sound from before is back");
                } else if let Some(variant) = self.playing() {
                    self.play_variant(variant);
                }
            }
            Connection::Disconnected => {
                if self.playing().is_some()
                    && let Some(run) = self.end_test()
                {
                    self.put_back = Some(run.before);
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

    /// What the downloader said last says nothing about the next search or dialog: it goes,
    /// and a failure goes from the status line too if it still stands there.
    pub(crate) fn forget_download_status(&mut self) {
        let said = self.reference_mut().forget_download_status();
        if let Some(failed) = said.filter(|said| said.outcome == DownloadOutcome::Failed) {
            self.model.unsay(&failed.text);
        }
    }

    /// Show a failed reference action in the status line; passes the value of a good one on.
    pub(crate) fn report<T>(&mut self, result: Result<T, RefError>) -> Option<T> {
        result
            .map_err(|e| self.model.say_error(failure_text(&e)))
            .ok()
    }

    fn on_reference(&mut self, event: RefEvent) {
        self.pending |= Changes::REFERENCE;
        // While reconnecting the state is still shown, but takes no edits.
        let connection = self.model.connection();
        let daemon = connection.state().filter(|_| connection.is_connected());
        let tuning = matches!(self.reference.tune_stage(), TuneStage::Fitting { .. });
        let replaced = daemon.is_some_and(|state| !state.bands.is_empty());
        match self.reference.handle(event, daemon) {
            None | Some(RefUpdate::Changed) => {}
            Some(RefUpdate::MeasurementLoaded { name }) => {
                self.model.say(format!("Loaded {name}"));
            }
            Some(RefUpdate::TargetAdded { name }) => {
                self.model.say(format!("Added the target {name}"));
            }
            Some(RefUpdate::Fitted { command, bands }) => {
                let command = self.with_headroom(command);
                if self.replace_chain("Auto-EQ".into(), command) == Action::Started {
                    self.model.say(match self.reference.tune_stage() {
                        TuneStage::Done { model } if tuning => tuned_note(model, replaced),
                        _ => format!("Auto-EQ: fitted {bands} bands"),
                    });
                }
            }
            Some(RefUpdate::NothingToCorrect) => self.model.say("Auto-EQ: nothing to correct"),
            Some(RefUpdate::Failed(e)) => self.model.say_error(failure_text(&e)),
        }
    }

    /// A whole-chain command with its preamp low enough for all it plays. The fit leaves room
    /// for what the graph shows, and a shelf goes on rising beyond that.
    fn with_headroom(&mut self, command: Command) -> Command {
        match (command, self.model.state()) {
            (
                Command::ApplyState {
                    preamp_db,
                    enabled,
                    bands,
                    effects,
                },
                Some(state),
            ) => {
                let (rate, channels) = (state.sample_rate, state.channels);
                let fitting = tone::clear_of_clipping(preamp_db, &bands, &effects, rate, channels);
                self.model.room_from = Some((preamp_db, self.model.load));
                Command::ApplyState {
                    preamp_db: fitting,
                    enabled,
                    bands,
                    effects,
                }
            }
            (other, _) => other,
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
        self.report(loaded);
    }

    pub(crate) fn clear_measurement(&mut self) {
        self.reference_mut().clear_measurement();
    }

    /// Add a curve file to the target library and select it.
    pub(crate) fn import_target(&mut self, path: &Path) {
        let imported = self.reference_mut().import_target(path);
        if let Some(name) = self.report(imported) {
            self.model.say(format!("Added the target {name}"));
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
            self.model
                .say(format!("Saved the EQ'd result as the target {name}"));
        }
    }

    fn on_profile_events(&mut self) {
        let mut events = self.model.take_profile_events();
        // A save keeps what is on screen with its profile; a switch handled first would have
        // replaced that already.
        events.sort_by_key(|event| !matches!(event, ProfileEvent::Saved { .. }));
        for event in events {
            match event {
                ProfileEvent::Saved { name } => {
                    let shown = self.reference.selection().names();
                    self.remember(daemon_name(&name), shown);
                }
                ProfileEvent::Renamed { from, to } => {
                    let (from, to) = (daemon_name(&from), daemon_name(&to));
                    self.reference.on_profile_renamed(&from, &to);
                    self.model.update_prefs(|prefs| {
                        if let Some(kept) = prefs.profile_reference.remove(&from) {
                            prefs.profile_reference.insert(to, kept);
                        }
                    });
                }
                ProfileEvent::Duplicated { from, to } => {
                    let (from, to) = (daemon_name(&from), daemon_name(&to));
                    self.reference.on_profile_duplicated(&from, &to);
                    self.model.update_prefs(|prefs| {
                        if let Some(kept) = prefs.profile_reference.get(&from).cloned() {
                            prefs.profile_reference.insert(to, kept);
                        }
                    });
                }
                ProfileEvent::Deleted { name } => {
                    let name = daemon_name(&name);
                    self.reference.on_profile_deleted(&name);
                    self.model.update_prefs(|prefs| {
                        prefs.profile_reference.remove(&name);
                    });
                }
                ProfileEvent::Activated { name, load } => {
                    self.leave_selection(load);
                    // The test's variants are gone, and so is the reason to go back.
                    if self.playing().is_some() {
                        self.end_test();
                    }
                    self.put_back = None;
                    self.show_remembered(&daemon_name(&name));
                }
                ProfileEvent::Returned { profile, load } => {
                    self.leave_selection(load);
                    match (self.left_selections.remove(&load), profile) {
                        (Some(left), _) => self.reference.show(left),
                        (None, Some(profile)) => self.show_remembered(&daemon_name(&profile)),
                        (None, None) => {}
                    }
                }
            }
        }
        // None of this was a choice of the user.
        self.selection = self.reference.selection();
        self.pending |= Changes::REFERENCE;
    }

    /// Keep the selection on screen for the way back, as the sound of `load` takes over.
    fn leave_selection(&mut self, load: u64) {
        let left = std::mem::replace(&mut self.measured_load, load);
        self.left_selections
            .insert(left, self.reference.selection());
        let steps: HashSet<u64> = self.model.origins().map(|o| o.load).collect();
        self.left_selections
            .retain(|left, _| *left == load || steps.contains(left));
    }

    /// Show what `profile` remembers. What is gone of it is said once, when the status line
    /// is free, and not as an error: the graph keeps what it showed.
    fn show_remembered(&mut self, profile: &str) {
        let remembered = self.model.prefs().profile_reference.get(profile);
        let gone = self.reference.on_profile_loaded(profile, remembered);
        if !gone.is_empty()
            && self.model.status().is_none()
            && self.told_gone.insert(profile.to_owned())
        {
            let verb = if gone.len() == 1 { "is" } else { "are" };
            self.model.say(format!(
                "The {} remembered for '{profile}' {verb} gone: the graph stays as it is",
                gone.join(" and the ")
            ));
        }
    }

    /// The user chose another measurement or target: the current profile remembers it.
    fn remember_selection(&mut self) {
        let shown = self.reference.selection();
        if shown == self.selection {
            return;
        }
        let names = shown.names();
        self.selection = shown;
        if let Some(profile) = self.model.current_profile().map(daemon_name) {
            self.remember(profile, names);
        }
    }

    /// From now on `profile` comes with what is on screen, by the names `shown`.
    fn remember(&mut self, profile: String, shown: ProfileReference) {
        self.reference.keep_measurement_for(&profile);
        // At once: the settings must not name a measurement that a kill would lose.
        self.save_reference();
        self.model.update_prefs(|prefs| {
            prefs.profile_reference.insert(profile, shown);
        });
    }

    fn on_picked_file(&mut self) {
        let Some((purpose, path)) = self.model.take_picked_file() else {
            return;
        };
        match purpose {
            Purpose::LoadMeasurement => self.load_measurement(&path),
            Purpose::ImportTarget => self.import_target(&path),
            // The model loads these itself.
            Purpose::LoadPreset | Purpose::LoadProfile | Purpose::LoadIr | Purpose::Export(_) => {}
        }
    }

    // ── Chain edits that span the models ─────────────────────────────────────

    /// Send a command that replaces the chain as one undo step of its own.
    fn replace_chain(&mut self, label: Label, command: Command) -> Action {
        if !self.model.check_editable() {
            return Action::Refused;
        }
        let Some(current) = self.model.chain_snapshot() else {
            return Action::Refused;
        };
        match chain_of(command, current) {
            Ok(target) => {
                self.model.restore(label, target);
            }
            Err(other) => {
                self.model.begin_gesture();
                self.model.edit(Edit::Whole(label), other);
                self.model.end_gesture();
            }
        }
        Action::Started
    }

    // ── Tone sliders ─────────────────────────────────────────────────────────

    /// The eight "Tune by ear" values of the chain as shown; all zero while disconnected.
    pub(crate) fn tone(&self) -> ToneValues {
        ToneValues::read(self.model.state().map_or(&[], |state| &state.bands))
    }

    /// Move one tone slider. A drag sends `Live` edits between `model.begin_gesture()` and
    /// `model.end_gesture()` and one `Commit` at its end; buttons and keys send `Commit`.
    pub(crate) fn set_tone(&mut self, slot: ToneSlot, db: f64, phase: EditPhase) {
        if !self.model.check_editable() {
            return;
        }
        let (Some(state), Some(own_db)) = (self.model.state(), self.own_preamp()) else {
            return;
        };
        // What there is to say at the end of a drag is measured from its start.
        let start = self
            .model
            .history
            .gesture_start()
            .map_or(state.preamp_db, |before| before.preamp_db);
        if let Some(command) = tone::set_slot(state, slot, db, phase) {
            self.send_tone(slot, command, own_db);
            self.model.room_from = Some((own_db, self.model.load));
        }
        if phase == EditPhase::Commit
            && let Some(note) = self.preamp_note(start)
        {
            self.model.say(note);
        }
    }

    /// The preamp the clip guard works down from: the one it found before it took any, for as
    /// long as the preamp shown is the one it left there. Otherwise the one shown, so a preamp
    /// that was set by hand, came with a profile or changed elsewhere is never raised.
    fn own_preamp(&self) -> Option<f64> {
        let state = self.model.state()?;
        let lent = self.model.room_from.filter(|&(own_db, load)| {
            let (rate, channels) = (state.sample_rate, state.channels);
            let left =
                tone::clear_of_clipping(own_db, &state.bands, &state.effects, rate, channels);
            load == self.model.load && (left - state.preamp_db).abs() < SAME_PREAMP_DB
        });
        Some(lent.map_or(state.preamp_db, |(own_db, _)| own_db))
    }

    /// Send a slider edit with the preamp that keeps it from clipping: `preamp_db` or less.
    /// The quieter of the two goes first.
    fn send_tone(&mut self, slot: ToneSlot, command: Command, preamp_db: f64) {
        let Some(state) = self.model.state() else {
            return;
        };
        let current = state.preamp_db;
        let fitting = |bands: &[BandState]| {
            let (rate, channels) = (state.sample_rate, state.channels);
            tone::clear_of_clipping(preamp_db, bands, &state.effects, rate, channels)
        };
        let edit = Edit::Dial(Dial::Tone(slot));
        // Shown at once, so the next edit of a drag starts from this one.
        match command {
            Command::ApplyState {
                enabled,
                bands,
                effects,
                ..
            } => {
                let preamp_db = fitting(&bands);
                let expected = [Pending::Preamp(preamp_db), Pending::Bands(bands.clone())];
                let command = Command::ApplyState {
                    preamp_db,
                    enabled,
                    bands,
                    effects,
                };
                self.model.edit_with(edit, command, expected);
            }
            Command::SetBand {
                index,
                freq,
                gain_db,
                q,
            } => {
                let mut bands = state.bands.clone();
                if let Some(band) = bands.get_mut(index) {
                    (band.freq, band.gain_db, band.q) = (freq, gain_db, q);
                }
                let db = fitting(&bands);
                let preamp = (Command::SetPreamp { db }, Pending::Preamp(db));
                let band = (command, Pending::Bands(bands));
                // The quieter order; only the first one is recorded, so both are one step.
                let (first, second) = match db.total_cmp(&current) {
                    Ordering::Less => (preamp, Some(band)),
                    Ordering::Equal => (band, None),
                    Ordering::Greater => (band, Some(preamp)),
                };
                self.model.edit_with(edit, first.0, [first.1]);
                if let Some((command, expected)) = second {
                    self.model.send_with(command, [expected]);
                }
            }
            other => self.model.edit(edit, other),
        }
    }

    /// What to say when the clip guard moved the preamp from `before_db`: where it is now, and
    /// when it went down, which effects that are on it cannot answer for.
    fn preamp_note(&self, before_db: f64) -> Option<String> {
        let state = self.model.state()?;
        let now = format::gain(state.preamp_db);
        if (state.preamp_db - before_db).abs() < SAME_PREAMP_DB {
            return None;
        }
        if state.preamp_db > before_db {
            return Some(format!("Preamp back up to {now}: there is room again"));
        }
        let lowered = format!("Preamp lowered to {now} to avoid clipping");
        let others: Vec<_> = tone::unpredictable(&state.effects)
            .map(FxEffectId::label)
            .collect();
        Some(match others.as_slice() {
            [] => lowered,
            [rest @ .., last] if !rest.is_empty() => {
                format!("{lowered}. {} and {last} can still clip", rest.join(", "))
            }
            only => format!("{lowered}. {} can still clip", only.concat()),
        })
    }

    /// Whether the sound as shown can clip, while it plays: for the hint that is there in
    /// both modes, whoever made the sound.
    pub(crate) fn clip_risk(&self) -> Option<ClipRisk> {
        let connection = self.model.connection();
        let state = connection.state().filter(|state| state.enabled)?;
        let (rate, channels) = (state.sample_rate, state.channels);
        let peak = tone::peak_db(&state.bands, &state.effects, rate, channels);
        let preamp_db = tone::under_peak(state.preamp_db, peak);
        (connection.is_connected() && preamp_db < state.preamp_db).then_some(ClipRisk {
            over_db: state.preamp_db + peak,
            preamp_db,
        })
    }

    /// Set the preamp to what [`Self::clip_risk`] asks for. The user chose it: it is their
    /// own from here on, as if set by hand.
    pub(crate) fn fit_preamp(&mut self) {
        if let Some(ClipRisk { preamp_db: db, .. }) = self.clip_risk() {
            self.model.room_from = None;
            let expected = [Pending::Preamp(db)];
            self.model.edit_with(
                Edit::Dial(Dial::Preamp),
                Command::SetPreamp { db },
                expected,
            );
        }
    }

    /// Simple mode: a profile the user just opened is turned down at once if it could clip,
    /// as the first move of a tone slider would do. Undoing the load takes it back as well.
    // shortcut: only loads asked for here; one made elsewhere (another client, a device
    // mapping) keeps its preamp and gets the hint in the status bar.
    fn make_room_after_load(&mut self) {
        let Some(state) = self.model.state() else {
            return;
        };
        let (before_db, effects) = (state.preamp_db, state.effects.clone());
        if let Some((db, Ordering::Less)) = self.room_for(&effects) {
            self.model.touch();
            self.model
                .send_with(Command::SetPreamp { db }, [Pending::Preamp(db)]);
            if let Some(note) = self.preamp_note(before_db) {
                self.model.say(note);
            }
        }
    }

    // ── Effects ──────────────────────────────────────────────────────────────
    // In Simple mode the preamp makes room for the effects whose gain is known, as it does for
    // the tone sliders. In Advanced mode the preamp is the user's own.

    /// Set how strong an effect is. Its slider wraps this in a gesture that ends with
    /// [`Self::end_effect_gesture`].
    pub(crate) fn set_effect_intensity(&mut self, effect: FxEffectId, value: f64) {
        let after = self.effects_with(|effects| effects.set(effect, value, true));
        let edit = Edit::Dial(Dial::Effect(effect));
        self.with_room(edit, after, |model| {
            model.set_effect_intensity(effect, value);
        });
    }

    /// Turn every effect off and to zero, as one undo step.
    pub(crate) fn reset_effects(&mut self) {
        let off = EffectsState::default();
        let Some((db, _)) = self.room_for(&off) else {
            return self.model.reset_effects();
        };
        if let Some(current) = self.model.chain_snapshot() {
            let before_db = current.preamp_db;
            let reset = Snapshot {
                effects: off,
                preamp_db: db,
                ..current
            };
            if self.model.restore(actions::EFFECTS_RESET.into(), reset) {
                // What happened, and what became of the preamp with it.
                let said = actions::effects_reset_note();
                let said = match self.preamp_note(before_db) {
                    Some(note) => format!("{said}. {note}"),
                    None => said,
                };
                self.model.say(said);
            }
        }
    }

    /// End the drag of an effect slider and say what became of the preamp.
    pub(crate) fn end_effect_gesture(&mut self) {
        let start = self.model.history.gesture_start().map(|b| b.preamp_db);
        self.model.end_gesture();
        if let Some(note) = start.and_then(|db| self.preamp_note(db)) {
            self.model.say(note);
        }
    }

    /// Turn an effect on or off, as one undo step.
    pub(crate) fn set_effect_enabled(&mut self, effect: FxEffectId, switch: Switch) {
        let before_db = self.model.state().map(|state| state.preamp_db);
        let after = self.effects_with(|effects| {
            let (value, _) = effects.get(effect);
            effects.set(effect, value, switch.is_on());
        });
        self.model.begin_gesture();
        self.with_room(actions::effect_switch(effect), after, |model| {
            model.set_effect_enabled(effect, switch);
        });
        self.model.end_gesture();
        if let Some(note) = before_db.and_then(|db| self.preamp_note(db)) {
            self.model.say(note);
        }
    }

    /// The effects as shown, after `change`.
    fn effects_with(&self, change: impl FnOnce(&mut EffectsState)) -> Option<EffectsState> {
        let mut effects = self.model.state()?.effects.clone();
        change(&mut effects);
        Some(effects)
    }

    /// Run an edit that leads to the effects `after`. In Simple mode the preamp goes down
    /// before it or back up after it, so the quieter of the two comes first; both are one undo
    /// step.
    fn with_room(
        &mut self,
        edit: Edit,
        after: Option<EffectsState>,
        change: impl FnOnce(&mut Model),
    ) {
        let preamp = |db| (Command::SetPreamp { db }, [Pending::Preamp(db)]);
        match after.and_then(|after| self.room_for(&after)) {
            Some((db, Ordering::Less)) => {
                let (command, expected) = preamp(db);
                self.model.edit_with(edit, command, expected);
                change(&mut self.model);
            }
            Some((db, Ordering::Greater)) => {
                change(&mut self.model);
                let (command, expected) = preamp(db);
                self.model.send_with(command, expected);
            }
            Some((_, Ordering::Equal)) | None => change(&mut self.model),
        }
    }

    /// In Simple mode, while the chain takes edits: the preamp that keeps the sound as shown
    /// from clipping once its effects are `after`, and how it compares to the one shown. From
    /// here on the guard has set the preamp.
    fn room_for(&mut self, after: &EffectsState) -> Option<(f64, Ordering)> {
        let simple = self.model.prefs().ui_mode == UiMode::Simple;
        let free = matches!(self.model.hold, Hold::Free) && self.model.connection().is_connected();
        let (state, own_db) = self.model.state().zip(self.own_preamp())?;
        let (rate, channels) = (state.sample_rate, state.channels);
        let db = tone::clear_of_clipping(own_db, &state.bands, after, rate, channels);
        let moved = db.total_cmp(&state.preamp_db);
        (simple && free && db.is_finite()).then(|| {
            self.model.room_from = Some((own_db, self.model.load));
            (db, moved)
        })
    }

    /// Set all eight sliders to a starting point, as one undo step.
    pub(crate) fn use_starting_point(&mut self, point: StartingPoint) {
        let (Some(state), Some(own_db)) = (self.model.state(), self.own_preamp()) else {
            return;
        };
        let before_db = state.preamp_db;
        let command = point.command(&DaemonState {
            preamp_db: own_db,
            ..state.clone()
        });
        // The status line already reports a refusal.
        if self.replace_chain(point.label().into(), command) == Action::Started {
            self.model.room_from = Some((own_db, self.model.load));
            if let Some(note) = self.preamp_note(before_db) {
                self.model.say(note);
            }
        }
    }

    // ── Listening test ───────────────────────────────────────────────────────
    // While a test runs the chain belongs to it: the model refuses other edits.

    pub(crate) fn listening_test(&self) -> Option<&ListeningTest> {
        self.test.as_ref().map(|run| &run.test)
    }

    /// The variant that is audible now.
    pub(crate) fn playing(&self) -> Option<Variant> {
        self.test.as_ref().and_then(|run| run.playing)
    }

    /// Start a test and play variant A of its first round.
    pub(crate) fn start_listening_test(&mut self) {
        if self.test.is_some() || !self.model.check_editable() {
            return;
        }
        if self.reference.is_fitting() {
            self.model
                .say_error("Auto-EQ is still running: wait for it first");
            return;
        }
        let Some(before) = self.model.chain_snapshot() else {
            return;
        };
        // With the power off both variants sound the same. The test works down from the
        // preamp the clip guard does.
        let audible = self
            .model
            .state()
            .zip(self.own_preamp())
            .map(|(state, own_db)| DaemonState {
                enabled: true,
                preamp_db: own_db,
                ..state.clone()
            });
        let Some(test) = audible.as_ref().map(ListeningTest::start) else {
            return;
        };
        self.model.room_from = audible.map(|state| (state.preamp_db, self.model.load));
        let quieter = test.shared_preamp() < before.preamp_db;
        self.test = Some(TestRun {
            test,
            before,
            playing: Some(Variant::A),
        });
        self.model.hold = Hold::Test;
        self.play_variant(Variant::A);
        if quieter {
            self.model
                .say("Preamp lowered during the test to avoid clipping");
        }
    }

    /// Make a variant of the current round audible. Not an undo step.
    pub(crate) fn play_variant(&mut self, variant: Variant) {
        if !self.can_steer_test() {
            return;
        }
        let Some(run) = &mut self.test else {
            return;
        };
        run.playing = Some(variant);
        let command = run.test.variant_state(variant);
        self.model.send(command);
        self.pending |= Changes::STATE;
    }

    /// Answer the current round and play variant A of the next one, or the result once
    /// [`ListeningTest::progress`] is finished.
    pub(crate) fn answer(&mut self, choice: Choice) {
        if !self.can_steer_test() {
            return;
        }
        if let Some(run) = &mut self.test {
            run.test.choose(choice);
            self.play_variant(Variant::A);
        }
    }

    /// Start over from the chain before the test.
    pub(crate) fn redo_listening_test(&mut self) {
        if !self.can_steer_test() {
            return;
        }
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
        if !self.can_steer_test() {
            return;
        }
        let Some(run) = self.end_test() else {
            return;
        };
        match chain_of(run.test.apply(), run.before.clone()) {
            Ok(result) if result != run.before => {
                // Not `restore`: that would undo to the last variant played.
                self.model.history.announce(Some("listening test".into()));
                let before_db = run.before.preamp_db;
                self.model.history.record_alone(run.before);
                self.model.apply_snapshot(result);
                let kept = "Your listening test result is now part of your sound";
                self.model.say(match self.preamp_note(before_db) {
                    Some(note) => format!("{kept}. {note}"),
                    None => kept.to_owned(),
                });
            }
            Ok(_) | Err(_) => self.model.play(run.before),
        }
    }

    /// End the test and put back the chain from before it. Not an undo step.
    pub(crate) fn stop_listening_test(&mut self) {
        if self.can_steer_test()
            && let Some(run) = self.end_test()
        {
            self.model.play(run.before);
        }
    }

    /// The test left the screen: put the sound from before it back and say so. A result is kept
    /// for [`Self::resume_listening_test`]. Without a connection nothing is given up yet.
    pub(crate) fn leave_listening_test(&mut self) {
        if self.playing().is_none() || !self.model.connection().is_connected() {
            return;
        }
        match &mut self.test {
            Some(run) if run.test.progress() == TestProgress::Finished => {
                run.playing = None;
                let before = run.before.clone();
                self.model.hold = Hold::Free;
                self.pending |= Changes::STATE;
                self.model.play(before);
                self.model.say(
                    "The sound from before is back. Your listening test result waits in Tune for me",
                );
            }
            Some(_) | None => {
                self.stop_listening_test();
                self.model
                    .say("The listening test ended: the sound from before is back");
            }
        }
    }

    /// Back at a result that waited: play it on top of the sound as it is now.
    pub(crate) fn resume_listening_test(&mut self) {
        let free = matches!(self.model.hold, Hold::Free) && !self.reference.is_fitting();
        if !free || self.playing().is_some() || !self.model.connection().is_connected() {
            return;
        }
        let before = self.model.shown();
        // With the power off the result could not be heard.
        let state = self
            .model
            .state()
            .filter(|state| state.enabled)
            .zip(self.own_preamp())
            .map(|(state, own_db)| DaemonState {
                preamp_db: own_db,
                ..state.clone()
            });
        if let Some(run) = &mut self.test
            && let (Some(before), Some(state)) = (before, state)
        {
            self.model.room_from = Some((state.preamp_db, self.model.load));
            run.test.rebase(&state);
            run.before = before;
            run.playing = Some(Variant::A);
            self.model.hold = Hold::Test;
            self.play_variant(Variant::A);
            // The line may still say that the sound from before is back.
            self.model.say("Your listening test result plays again");
        }
    }

    /// Whether a test runs and the daemon can hear about it: the answers and the way back
    /// must not get lost in a short connection loss.
    fn can_steer_test(&mut self) -> bool {
        self.playing().is_some() && self.model.check_connected()
    }

    fn end_test(&mut self) -> Option<TestRun> {
        let run = self.test.take()?;
        self.model.hold = Hold::Free;
        self.pending |= Changes::STATE;
        Some(run)
    }
}

/// A profile name the way the daemon cleans it, which is the key the reference layer
/// stores a profile's measurement under.
fn daemon_name(name: &str) -> String {
    ProfileName::parse(name).map_or_else(|_| name.to_owned(), |name| name.to_string())
}

/// The chain a whole-chain command leads to, or the command back if it is another kind.
/// What such a command leaves alone comes from `current`.
fn chain_of(command: Command, current: Snapshot) -> Result<Snapshot, Command> {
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
            ..current
        }),
        other => Err(other),
    }
}

/// What "Tune for me" says when it has set the sound for `model`: also that the tuning from
/// before is gone, whether it came from the listening test, the sliders or a profile, and how
/// to get it back.
fn tuned_note(model: &str, replaced: bool) -> String {
    if replaced {
        format!("Tuned for {model}. This replaced the tuning you had: {MODIFIER}+Z brings it back")
    } else {
        format!("Tuned for {model}")
    }
}

/// The downloader words its own failures ("fetch failed: …"); the rest speak for themselves.
/// An error as the status line says it: a sentence, not the line of a log.
fn failure_text(error: &RefError) -> String {
    match error {
        RefError::Download { detail } if !detail.is_empty() => detail.clone(),
        // These begin with the name of a file, which keeps its letters.
        RefError::NotACurve { .. } | RefError::CurveTooLarge { .. } => with_causes(error),
        RefError::ReadCurve { .. }
        | RefError::Demo
        | RefError::WriteTarget { .. }
        | RefError::RemoveTarget { .. }
        | RefError::NoMeasurement
        | RefError::NoTarget
        | RefError::NotConnected
        | RefError::FitRunning
        | RefError::Spawn(_)
        | RefError::DownloaderStopped
        | RefError::Download { .. } => capitalized(&with_causes(error)),
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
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

    /// Whether the daemon was asked to do anything since the last call, beyond reporting.
    pub(crate) fn asked_nothing(&mut self) -> bool {
        use super::worker::Request;
        let workers = self.workers.iter();
        let mut requests = workers.flat_map(|workers| workers.requests.try_iter());
        !requests.any(|request| matches!(request, Request::Send(_) | Request::Run { .. }))
    }

    /// The saves sent to the daemon since the last call, each with its revision.
    pub(crate) fn sent_saves(&mut self) -> Vec<(super::worker::Op, u64)> {
        let mut ops = self.sent_ops();
        ops.retain(|(op, _)| matches!(op, super::worker::Op::Save { .. }));
        ops
    }

    /// The operations sent to the daemon since the last call, each with its revision.
    pub(crate) fn sent_ops(&mut self) -> Vec<(super::worker::Op, u64)> {
        use super::worker::Request;
        let workers = self.workers.iter();
        workers
            .flat_map(|workers| workers.requests.try_iter())
            .filter_map(|request| match request {
                Request::Run { op, revision } => Some((op, revision)),
                _ => None,
            })
            .collect()
    }

    /// What the service thread was asked since the last call.
    pub(crate) fn sent_to_services(&mut self) -> Vec<super::service::ServiceRequest> {
        let workers = self.workers.iter();
        workers
            .flat_map(|workers| workers.service.try_iter())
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
