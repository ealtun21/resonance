use super::actions::{Axis, Switch};
use super::browser::ExportSource;
use super::labels::{AdvancedFeature, MODIFIER};
use super::library::{Accept, QuitDecision};
use super::prefs::{Loaded, UiMode};
use super::profiles::{Change, Phase, ProfileSummary};
use super::service::ServiceManager;
use super::worker::{CommandError, OpOutput};
use super::*;
use resonance_ipc::{
    AuditionMode, BandDynamics, BandState, BandType, ChannelMask, ConvolutionState, FxEffectId,
};

/// A model whose worker threads are played by the test.
struct Rig {
    model: Model,
    workers: Workers,
    daemon: DaemonState,
    /// The slots of the daemon played by [`Rig::serve`].
    stored: [Option<DaemonState>; 2],
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

impl Rig {
    fn offline() -> Self {
        let (model, workers) = Model::new(Source::Daemon, Loaded::default(), None);
        Self {
            model,
            workers,
            daemon: demo::state(),
            stored: [None, None],
        }
    }

    /// Connected, with the demo profiles, and nothing left to report.
    fn new() -> Self {
        let mut rig = Self::offline();
        rig.poll();
        rig.model
            .apply_event(AppEvent::Daemon(DaemonEvent::Profiles {
                names: demo::profiles(),
                saved: Some(demo::saved()),
            }));
        rig.daemon(DaemonEvent::Mappings(demo::mappings()));
        rig.requests();
        rig
    }

    fn daemon(&mut self, event: DaemonEvent) -> Changes {
        self.model.apply_event(AppEvent::Daemon(event))
    }

    fn poll(&mut self) -> Changes {
        let state = Box::new(self.daemon.clone());
        self.daemon(DaemonEvent::State(state))
    }

    fn requests(&self) -> Vec<Request> {
        self.workers.requests.try_iter().collect()
    }

    fn commands(&self) -> Vec<Command> {
        self.requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Send(cmd) => Some(cmd),
                _ => None,
            })
            .collect()
    }

    /// Answer the one queued operation.
    fn finish(&mut self, result: Result<OpOutput, CommandError>) -> Changes {
        let mut runs = self.requests().into_iter().filter_map(|r| match r {
            Request::Run { op, revision } => Some((op, revision)),
            _ => None,
        });
        let (op, revision) = runs.next().expect("no operation was queued");
        assert!(runs.next().is_none());
        self.daemon(DaemonEvent::OpDone {
            op,
            revision,
            result,
        })
    }

    /// Do everything that was asked the way the daemon does, then report the state.
    fn serve(&mut self) {
        loop {
            let requests = self.requests();
            if requests.is_empty() {
                break;
            }
            for request in requests {
                match request {
                    Request::Send(command) => self.obey(command),
                    Request::Run { op, revision } => {
                        let result = self.run(&op);
                        self.daemon(DaemonEvent::OpDone {
                            op,
                            revision,
                            result,
                        });
                    }
                    _ => {}
                }
            }
        }
        self.poll();
    }

    fn obey(&mut self, command: Command) {
        let d = &mut self.daemon;
        match command {
            Command::ApplyState {
                preamp_db,
                enabled,
                bands,
                effects,
            } => {
                (d.preamp_db, d.enabled) = (preamp_db, enabled);
                (d.bands, d.effects) = (bands, effects);
            }
            Command::SetPreamp { db } => d.preamp_db = db,
            Command::SetPhaseMode { linear } => d.phase_mode_linear = linear,
            Command::SetDither { bits } => d.dither_bits = bits,
            Command::ClearConvolutionIr => d.convolution = None,
            Command::SetConvolutionIr { path } => d.convolution = Some(impulse(&path)),
            Command::SetConvolutionEnabled { enabled } => {
                d.convolution.as_mut().unwrap().enabled = enabled;
            }
            Command::LoadProfile { name } => {
                let Some(SavedProfile::Ready(file)) = self.model.saved.get(&name) else {
                    panic!("no file for {name}");
                };
                (d.preamp_db, d.enabled) = (file.preamp_db, file.enabled);
                (d.bands, d.effects) = (file.bands.clone(), file.effects.clone());
                d.phase_mode_linear = file.phase == Phase::Linear;
                d.dither_bits = file.dither_bits;
                d.convolution = file.convolution.as_ref().map(|ir| impulse(&ir.path));
                d.current_preset = Some(name);
            }
            other => panic!("not played: {other:?}"),
        }
    }

    /// Quit the GUI and start it again, with the same daemon and files.
    fn restart_gui(&mut self) {
        let saved = self.start_gui();
        self.connect_gui(saved);
    }

    /// Kill the GUI and start it again with the settings it had. Returns the profile files
    /// for [`Rig::connect_gui`].
    fn start_gui(&mut self) -> HashMap<String, SavedProfile> {
        let saved = self.model.saved.clone();
        let loaded = Loaded {
            prefs: self.model.prefs().clone(),
            ..Loaded::default()
        };
        (self.model, self.workers) = Model::new(Source::Daemon, loaded, None);
        saved
    }

    /// The daemon answers a GUI that has just started: first the sound, then the profiles.
    fn connect_gui(&mut self, saved: HashMap<String, SavedProfile>) {
        self.poll();
        self.daemon(DaemonEvent::Profiles {
            names: saved.keys().cloned().collect(),
            saved: Some(saved),
        });
    }

    /// The daemon starts again: it plays the sound it played last under the same name, and
    /// its slots are empty.
    fn restart_daemon(&mut self) {
        self.stored = [None, None];
    }

    /// Whether the GUI asked the daemon to do anything since the last look.
    fn asked_nothing(&self) -> bool {
        let asks = |request: &Request| matches!(request, Request::Send(_) | Request::Run { .. });
        !self.requests().iter().any(asks)
    }

    fn run(&mut self, op: &Op) -> Result<OpOutput, CommandError> {
        let index = |slot: AbSlot| usize::from(slot == AbSlot::B);
        match op {
            Op::StoreSlot { slot, .. } => self.stored[index(*slot)] = Some(self.daemon.clone()),
            Op::RecallSlot { slot, .. } => match &self.stored[index(*slot)] {
                // The name stays the one of the last load.
                Some(sound) => {
                    self.daemon = DaemonState {
                        current_preset: self.daemon.current_preset.clone(),
                        ..sound.clone()
                    }
                }
                None => return Err(CommandError::Daemon("slot is empty".into())),
            },
            Op::Load { name, .. } => {
                self.daemon.preamp_db = -9.0;
                self.daemon.current_preset = Some(name.clone());
                self.file_of(name);
            }
            Op::MapDevice { profile, .. } => {
                self.daemon.preamp_db = -9.0;
                self.file_of(profile);
            }
            other => panic!("not played: {other:?}"),
        }
        Ok(OpOutput::Done)
    }

    /// The file of `name` holds what the daemon plays now.
    fn file_of(&mut self, name: &str) {
        let saved = SavedProfile::Ready(ProfileSummary::from(&self.daemon));
        self.model.saved.insert(name.into(), saved);
    }

    /// Another program loads `name`, a profile with the sound the daemon plays now.
    fn loaded_elsewhere(&mut self, name: &str) {
        self.file_of(name);
        self.daemon.current_preset = Some(name.into());
        self.poll();
    }

    fn preamp(&self) -> f64 {
        self.model.state().unwrap().preamp_db
    }

    fn bands(&self) -> &[BandState] {
        &self.model.state().unwrap().bands
    }

    fn wait(&mut self, ms: u64) {
        self.model.skew += Duration::from_millis(ms);
    }

    fn text(&self) -> &str {
        self.model.status().map_or("", |s| s.text.as_str())
    }
}

fn impulse(path: &str) -> ConvolutionState {
    ConvolutionState {
        path: path.into(),
        name: "x".into(),
        ir_sample_rate: 48_000.0,
        ir_channels: 1,
        taps: 64,
        latency_frames: 128,
        enabled: true,
    }
}

fn denied() -> Result<OpOutput, CommandError> {
    Err(CommandError::Daemon("no".into()))
}

// ── Snapshots and connection ─────────────────────────────────────────────────

#[test]
fn a_snapshot_reports_only_what_differs() {
    let mut rig = Rig::offline();
    let first = rig.poll();
    assert!(first.contains(Changes::CONNECTION | Changes::STATE | Changes::METERS));
    assert_eq!(rig.requests(), []);
    assert_eq!(rig.poll(), Changes::NONE);

    rig.daemon.meters.out_peak = 0.9;
    assert_eq!(rig.poll(), Changes::METERS);
    rig.daemon.spectrum[3] += 0.1;
    assert_eq!(rig.poll(), Changes::METERS);
    assert_eq!(rig.model.frame().spectrum, rig.daemon.spectrum);

    rig.daemon.preamp_db = -1.0;
    assert_eq!(rig.poll(), Changes::STATE);
}

#[test]
fn a_clip_stays_lit_for_a_quarter_second() {
    let mut rig = Rig::new();
    rig.daemon.meters.clip = true;
    rig.poll();
    rig.daemon.meters.clip = false;
    rig.wait(200);
    rig.poll();
    assert!(rig.model.is_clipping());
    rig.wait(60);
    assert_eq!(rig.model.tick(), Changes::METERS);
    assert!(!rig.model.is_clipping());
}

#[test]
fn a_short_loss_keeps_the_state_but_takes_no_edits() {
    let mut rig = Rig::new();
    assert_eq!(rig.daemon(DaemonEvent::Reconnecting), Changes::CONNECTION);
    assert!(rig.model.state().is_some() && !rig.model.connection().is_connected());
    rig.model.set_preamp(-3.0);
    assert!(rig.commands().is_empty());
    assert!(!rig.model.is_dirty() && !rig.model.can_undo());
    assert_eq!(rig.text(), NOT_CONNECTED);
    assert!(rig.poll().contains(Changes::CONNECTION));
    rig.daemon(DaemonEvent::Reconnecting);
    rig.daemon(DaemonEvent::Disconnected);
    assert!(rig.model.state().is_none());
}

#[test]
fn a_drag_cut_off_by_a_lost_connection_does_not_swallow_later_edits() {
    let mut rig = Rig::new();
    rig.model.begin_gesture();
    rig.model.set_preamp(-1.0);
    rig.serve();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.poll();
    rig.wait(1000);
    rig.model.set_preamp(-2.0);
    rig.model.undo();
    assert!(near(rig.preamp(), -1.0));
}

#[test]
fn the_undo_history_ends_with_the_daemon_but_outlives_a_stall() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-1.0);
    rig.wait(1000);
    rig.model.set_preamp(-2.0);
    rig.model.undo();
    rig.serve();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.poll();
    assert!(rig.model.can_undo() && rig.model.can_redo());
    rig.daemon(DaemonEvent::Reconnecting);
    rig.daemon(DaemonEvent::Disconnected);
    rig.poll();
    assert!(!rig.model.can_undo() && !rig.model.can_redo());

    // A restart too quick to be reported as a loss shows the sound all the way.
    rig.model.set_preamp(-1.0);
    rig.serve();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.daemon(DaemonEvent::Restarted);
    assert!(rig.model.state().is_some());
    rig.poll();
    assert!(!rig.model.can_undo());
}

#[test]
fn every_action_is_refused_without_a_daemon() {
    let mut rig = Rig::offline();
    let m = &mut rig.model;
    m.add_default_band();
    m.remove_band(0);
    m.set_effect_intensity(FxEffectId::Bass, 0.5);
    m.reset_effects();
    m.undo();
    m.set_output("x".into());
    assert_eq!(m.save_profile("New"), Action::Refused);
    assert_eq!(m.switch_slot(AbSlot::B), Action::Refused);
    assert!(rig.commands().is_empty());
}

#[test]
fn messages_expire_after_four_seconds() {
    let mut rig = Rig::new();
    rig.model.say("hello");
    rig.wait(3900);
    rig.model.tick();
    assert_eq!(rig.text(), "hello");
    rig.wait(200);
    assert_eq!(rig.model.tick(), Changes::STATUS);
    assert!(rig.model.status().is_none());
}

// ── Edits, undo, dirty ───────────────────────────────────────────────────────

#[test]
fn an_edit_shows_at_once_and_holds_against_older_snapshots() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    assert!(rig.model.take_changes().contains(Changes::STATE));
    assert_eq!(rig.commands().len(), 1);
    rig.poll();
    assert!(near(rig.model.state().unwrap().preamp_db, -3.0));
    rig.daemon.preamp_db = -3.0;
    assert_eq!(rig.poll(), Changes::NONE);
    rig.daemon.preamp_db = -5.0;
    rig.poll();
    assert!(near(rig.model.state().unwrap().preamp_db, -5.0));
}

#[test]
fn a_failed_command_takes_the_shown_value_back() {
    let mut rig = Rig::new();
    let before = rig.model.state().unwrap().preamp_db;
    rig.model.set_preamp(-3.0);
    rig.daemon(DaemonEvent::CommandFailed {
        command: Command::SetPreamp { db: -3.0 },
        error: CommandError::Daemon("bad".into()),
    });
    assert!(near(rig.model.state().unwrap().preamp_db, before));
    assert_eq!(rig.text(), "Sound engine: bad");
    assert_eq!(rig.model.status().unwrap().kind, StatusKind::Error);
}

#[test]
fn a_value_that_returns_to_the_last_report_does_not_flicker() {
    let mut rig = Rig::new();
    let start = rig.daemon.preamp_db;
    rig.model.set_preamp(start + 1.0);
    rig.model.set_preamp(start);
    // Taken between the two commands.
    rig.daemon.preamp_db = start + 1.0;
    rig.poll();
    assert!(near(rig.model.state().unwrap().preamp_db, start));
}

#[test]
fn a_failed_command_leaves_other_values_alone() {
    let mut rig = Rig::new();
    let before = rig.daemon.preamp_db;
    rig.model.set_preamp(-3.0);
    rig.model.set_app_volume("firefox.41", 0.5);
    rig.daemon(DaemonEvent::CommandFailed {
        command: Command::SetPreamp { db: -3.0 },
        error: CommandError::Daemon("bad".into()),
    });
    let state = rig.model.state().unwrap();
    assert!(near(state.preamp_db, before) && near(state.apps[0].volume, 0.5));
}

#[test]
fn an_ignored_edit_gives_way_after_two_seconds_without_any_event() {
    let mut rig = Rig::new();
    let before = rig.model.state().unwrap().preamp_db;
    rig.model.set_preamp(-3.0);
    rig.model.take_changes();
    rig.wait(2100);
    assert!(rig.model.tick().contains(Changes::STATE));
    assert!(near(rig.model.state().unwrap().preamp_db, before));
}

#[test]
fn undo_and_redo_send_the_whole_chain() {
    let mut rig = Rig::new();
    let before = rig.model.state().unwrap().preamp_db;
    rig.model.begin_gesture();
    for db in [-1.0, -2.0, -3.0] {
        rig.model.set_preamp(db);
        rig.wait(1000);
    }
    rig.model.end_gesture();
    rig.model.set_dither(Some(16));
    rig.commands();

    rig.model.undo();
    assert!(matches!(
        rig.commands().as_slice(),
        [
            Command::ApplyState { .. },
            Command::SetDither { bits: None }
        ]
    ));
    rig.model.undo();
    assert!(near(rig.model.state().unwrap().preamp_db, before));
    assert!(!rig.model.can_undo());
    rig.model.redo();
    assert!(near(rig.model.state().unwrap().preamp_db, -3.0));
    rig.model.redo();
    assert_eq!(rig.model.state().unwrap().dither_bits, Some(16));
    assert!(!rig.model.can_redo());
}

#[test]
fn a_gesture_that_ends_where_it_began_leaves_no_step() {
    let mut rig = Rig::new();
    let start = rig.preamp();
    rig.model.set_dither(Some(16));
    rig.wait(1000);
    // A press on the track jumps, the second press of the double click resets.
    for db in [start - 5.0, start] {
        rig.model.begin_gesture();
        rig.model.set_preamp(db);
        rig.model.end_gesture();
        rig.wait(100);
    }
    // The next notch is a step of its own, not part of the one that is gone.
    rig.model.begin_gesture();
    rig.model.set_preamp(start + 1.0);
    rig.model.end_gesture();
    rig.model.undo();
    assert!(near(rig.preamp(), start));
    assert_eq!(rig.model.state().unwrap().dither_bits, Some(16));

    // Out and back in one drag.
    rig.model.begin_gesture();
    rig.model.set_preamp(start - 5.0);
    rig.model.set_preamp(start);
    rig.model.end_gesture();
    rig.model.undo();
    assert_eq!(rig.model.state().unwrap().dither_bits, None);
    assert!(!rig.model.can_undo());
}

#[test]
fn undo_and_redo_say_what_they_changed() {
    type Act = fn(&mut Model);
    let acts: [(Act, &str); 20] = [
        (|m| m.set_preamp(-2.0), "preamp"),
        (|m| m.set_power(Switch::Off), "power"),
        (|m| m.set_dither(Some(16)), "dither"),
        (|m| m.set_phase(Phase::Linear), "phase mode"),
        (|m| m.set_band_gain(2, -7.0), "band 3 gain"),
        (|m| m.set_band_freq(2, 700.0), "band 3 frequency"),
        (|m| m.set_band_q(2, 3.3), "band 3 Q"),
        (|m| m.drag_band(2, 700.0, -7.0), "band 3"),
        (
            |m| {
                let gain = m.state().unwrap().bands[2].gain_db;
                // Up and back down on the way: only where the drag ends counts.
                m.begin_gesture();
                m.drag_band(2, 600.0, gain + 1.0);
                m.drag_band(2, 700.0, gain);
                m.end_gesture();
            },
            "band 3 frequency",
        ),
        (
            |m| {
                let freq = m.state().unwrap().bands[2].freq;
                m.drag_band(2, freq, -7.0);
            },
            "band 3 gain",
        ),
        (|m| m.set_band_type(2, BandType::Notch), "band 3 type"),
        (
            |m| m.set_band_dynamics(1, Some(BandDynamics::DEFAULT)),
            "band 2 dynamics",
        ),
        (
            |m| {
                let set = |ms| {
                    Some(BandDynamics {
                        attack_ms: ms,
                        ..BandDynamics::DEFAULT
                    })
                };
                m.set_band_dynamics(1, set(5.0));
                m.set_band_dynamics(1, set(50.0));
            },
            "band 2 attack",
        ),
        (|m| m.remove_band(0), "removed band 1"),
        (
            |m| m.set_effect_intensity(FxEffectId::Bass, -0.5),
            "Bass effect",
        ),
        (|m| m.load_convolution("/x.wav".into()), "impulse response"),
        (fit_nothing, "Auto-EQ"),
        (Model::reset_effects, "effects reset"),
        (
            |m| assert_eq!(m.load_profile("Late Night"), Action::Started),
            "loaded profile Late Night",
        ),
        (
            |m| {
                m.fake_slot(SlotContent::Stored);
                assert_eq!(m.switch_slot(AbSlot::B), Action::Started);
            },
            "A/B switch",
        ),
    ];
    for (act, label) in acts {
        let mut rig = Rig::new();
        rig.stored[1] = Some(DaemonState {
            preamp_db: -11.0,
            ..demo::state()
        });
        act(&mut rig.model);
        let runs = rig.requests();
        for request in runs {
            if let Request::Run { op, revision } = request {
                let result = rig.run(&op);
                rig.daemon(DaemonEvent::OpDone {
                    op,
                    revision,
                    result,
                });
            }
        }
        rig.model.undo();
        assert_eq!(rig.text(), format!("Undone: {label}"));
        rig.model.redo();
        assert_eq!(rig.text(), format!("Redone: {label}"));
    }

    let mut rig = Rig::new();
    rig.model.undo();
    assert_eq!(rig.text(), "Nothing to undo");
    rig.model.redo();
    assert_eq!(rig.text(), "Nothing to redo");
    assert!(rig.requests().is_empty() && !rig.model.is_dirty());

    // Made by another client, and from a file.
    let mut rig = Rig::new();
    rig.daemon.current_preset = Some("/home/me/Pop.toml".into());
    rig.poll();
    rig.model.undo();
    assert_eq!(rig.text(), "Undone: loaded profile Pop.toml");
}

#[test]
fn only_quick_repeats_on_one_dial_are_one_step() {
    let sound = |model: &Model| {
        model.shown().map(|mut shown| {
            shown.origin = undo::Origin::default();
            shown
        })
    };
    let steps = |act: fn(&mut Model)| {
        let mut rig = Rig::new();
        let before = sound(&rig.model);
        act(&mut rig.model);
        let mut steps = 0;
        while rig.model.can_undo() {
            rig.model.undo();
            steps += 1;
        }
        assert_eq!(sound(&rig.model), before);
        steps
    };
    assert_eq!(steps(|m| (0..30).for_each(|_| m.add_default_band())), 30);
    assert_eq!(
        steps(|m| (0..4).for_each(|_| m.toggle_band_channel(2, 0))),
        4
    );
    assert_eq!(steps(|m| (0..3).for_each(|_| m.remove_band(0))), 3);
    assert_eq!(
        steps(|m| {
            m.set_effect_enabled(FxEffectId::Bass, Switch::Off);
            m.set_effect_enabled(FxEffectId::Bass, Switch::On);
            m.set_phase(Phase::Linear);
        }),
        3
    );
    // Repeats of one value, by a button or by the wheel; another value or band is apart.
    assert_eq!(
        steps(|m| [1.0, 2.0, 3.0].into_iter().for_each(|db| m.set_preamp(db))),
        1
    );
    assert_eq!(
        steps(|m| {
            m.set_band_gain(1, 5.0);
            m.set_band_gain(1, 6.0);
            m.set_band_q(1, 3.0);
            m.set_band_q(2, 3.0);
        }),
        3
    );
    // Off to on and up by one move of its slider.
    assert_eq!(
        steps(|m| m.set_effect_intensity(FxEffectId::Surround, 0.77)),
        1
    );
}

#[test]
fn wheel_notches_on_two_bands_are_two_steps() {
    let mut rig = Rig::new();
    for (index, gain) in [(1, 5.0), (1, 6.0), (2, 5.0), (2, 6.0)] {
        rig.model.begin_gesture();
        rig.model.set_band_gain(index, gain);
        rig.model.end_gesture();
    }
    rig.model.undo();
    assert!(near(rig.bands()[1].gain_db, 6.0));
    rig.model.undo();
    assert!(!rig.model.can_undo());
    assert_eq!(rig.bands(), rig.daemon.bands);
}

#[test]
fn plain_sends_are_neither_undoable_nor_unsaved() {
    let mut rig = Rig::new();
    rig.model.set_output("bluez.hd660s".into());
    rig.model.follow_default_output();
    rig.model.swap_channels(0, 1);
    rig.model.clear_routing();
    rig.model.set_app_volume("firefox.41", 9.0);
    rig.model
        .set_sink_mute("bluez_output.AC_12_2F.1", Switch::On);
    assert_eq!(rig.commands().len(), 6);
    assert!(!rig.model.is_dirty() && !rig.model.can_undo());
    let state = rig.model.state().unwrap();
    assert!(near(state.apps[0].volume, 4.0));
    assert!(state.sinks[1].muted);
}

/// The step an Auto-EQ result takes, here one that removes every band.
fn fit_nothing(model: &mut Model) {
    if let Some(current) = model.chain_snapshot() {
        model.restore(
            "Auto-EQ".into(),
            Snapshot {
                preamp_db: -4.0,
                enabled: true,
                bands: Vec::new(),
                ..current
            },
        );
    }
}

#[test]
fn fitted_eq_is_one_step_and_an_identical_one_is_none() {
    let mut rig = Rig::new();
    fit_nothing(&mut rig.model);
    fit_nothing(&mut rig.model);
    assert_eq!(rig.commands().len(), 1);
    assert!(rig.bands().is_empty());
    rig.model.undo();
    assert!(!rig.model.can_undo());
    assert_eq!(rig.bands(), rig.daemon.bands);
}

// ── Bands ────────────────────────────────────────────────────────────────────

#[test]
fn a_new_band_is_selected() {
    let mut rig = Rig::new();
    let count = rig.bands().len();
    rig.model.add_default_band();
    let (index, band) = rig.model.selected_band().unwrap();
    assert_eq!((index, band.band_type), (count, BandType::Peaking));
    assert!(near(band.freq, 1000.0) && near(band.q, 1.4));
    // An older snapshot must not move the selection back.
    rig.poll();
    assert_eq!(rig.model.selected_band().unwrap().0, count);
}

#[test]
fn undo_and_redo_select_the_band_they_change() {
    let selected = |rig: &Rig| rig.model.selected_band().map(|(index, _)| index);
    let mut rig = Rig::new();
    let count = rig.bands().len();
    rig.model.set_band_gain(2, -7.0);
    rig.model.select_band(0);
    rig.model.undo();
    assert_eq!(selected(&rig), Some(2));
    rig.model.select_band(0);
    rig.model.redo();
    assert_eq!(selected(&rig), Some(2));

    // The second one is just like the first.
    rig.model.add_default_band();
    rig.model.add_default_band();
    rig.model.undo();
    assert_eq!(selected(&rig), Some(count));
    rig.model.select_band(0);
    rig.model.redo();
    assert_eq!(selected(&rig), Some(count + 1));

    rig.model.select_band(0);
    rig.model.remove_band(1);
    rig.model.undo();
    assert_eq!(selected(&rig), Some(1));
    rig.model.redo();
    assert_eq!(selected(&rig), Some(1));
    // The last one goes: the one before it is next.
    rig.model.remove_band(count);
    rig.model.undo();
    rig.model.redo();
    assert_eq!(selected(&rig), Some(count - 1));

    // Neither other values nor a whole new curve move the selection.
    rig.model.select_band(1);
    rig.model.set_preamp(-3.0);
    rig.model.undo();
    assert_eq!(selected(&rig), Some(1));
    fit_nothing(&mut rig.model);
    rig.model.undo();
    rig.model.redo();
    assert_eq!(selected(&rig), None);
}

#[test]
fn removing_a_band_keeps_selection_and_lock_on_their_bands() {
    let mut rig = Rig::new();
    rig.model.toggle_axis_lock(3, Axis::Gain);
    let freq = rig.bands()[3].freq;
    rig.model.remove_band(1);
    assert!(near(rig.model.selected_band().unwrap().1.freq, freq));
    let lock = AxisLock {
        band: 2,
        held: Axis::Gain,
    };
    assert_eq!(rig.model.axis_lock(), Some(lock));
    rig.model.remove_band(4);
    assert_eq!(rig.model.axis_lock(), Some(lock));
    rig.model.remove_band(2);
    assert_eq!(rig.model.axis_lock(), None);
    rig.model.remove_band(99);
    assert_eq!(rig.commands().len(), 3);
}

#[test]
fn a_shrunken_band_list_clamps_the_selection() {
    let mut rig = Rig::new();
    rig.model.toggle_axis_lock(4, Axis::Frequency);
    rig.daemon.bands.truncate(2);
    rig.poll();
    assert_eq!(rig.model.selected_band().unwrap().0, 1);
    assert_eq!(rig.model.axis_lock(), None);
    rig.daemon.bands.clear();
    rig.poll();
    assert!(rig.model.selected_band().is_none());
}

#[test]
fn a_drag_respects_the_axis_lock() {
    let mut rig = Rig::new();
    let start = rig.bands()[1].clone();
    rig.model.toggle_axis_lock(1, Axis::Frequency);
    rig.model.drag_band(1, 500.0, 5.0);
    assert!(near(rig.bands()[1].freq, start.freq) && near(rig.bands()[1].gain_db, 5.0));
    rig.model.toggle_axis_lock(1, Axis::Gain);
    rig.model.drag_band(1, 500.0, 9.0);
    assert!(near(rig.bands()[1].freq, 500.0) && near(rig.bands()[1].gain_db, 5.0));
    rig.model.toggle_axis_lock(1, Axis::Gain);
    rig.model.drag_band(1, 600.0, 99.0);
    assert!(near(rig.bands()[1].freq, 600.0) && near(rig.bands()[1].gain_db, 40.0));
}

#[test]
fn band_values_are_clamped_and_useless_edits_skipped() {
    let mut rig = Rig::new();
    rig.daemon.sample_rate = 32_000.0;
    rig.poll();
    rig.model.set_band_freq(0, 20_000.0);
    assert!(rig.bands()[0].freq < 16_000.0);
    rig.commands();
    rig.model.dirty = false;
    let band = rig.bands()[0].clone();
    rig.model.set_band_freq(0, 20_000.0);
    rig.model.set_band_gain(0, band.gain_db);
    rig.model.set_band_gain(0, f64::NAN);
    rig.model.set_band_q(0, f64::INFINITY);
    rig.model.set_band_slope(0, 13);
    rig.model.set_band_enabled(0, band.enabled.into());
    rig.model.set_band_gain(99, 1.0);
    // Band 0 is a shelf: no dynamics.
    rig.model.set_band_dynamics(0, Some(BandDynamics::DEFAULT));
    assert!(rig.commands().is_empty() && !rig.model.is_dirty());
}

#[test]
fn leaving_peaking_drops_the_dynamics_like_the_daemon_does() {
    let mut rig = Rig::new();
    let wild = BandDynamics {
        attack_ms: 0.0,
        ..BandDynamics::DEFAULT
    };
    rig.model.set_band_dynamics(1, Some(wild));
    assert!(near(rig.bands()[1].dynamics.unwrap().attack_ms, 0.1));
    rig.model.set_band_type(1, BandType::Notch);
    assert!(rig.bands()[1].dynamics.is_none());
}

#[test]
fn channel_toggles_turn_a_full_mask_back_into_all() {
    let mut rig = Rig::new();
    rig.model.toggle_band_channel(0, 1);
    assert_eq!(rig.bands()[0].channels, ChannelMask::single(0));
    rig.model.toggle_band_channel(0, 1);
    assert_eq!(rig.bands()[0].channels, ChannelMask::ALL);
}

#[test]
fn audition_toggles_and_switches_mode() {
    let mut rig = Rig::new();
    rig.model.toggle_audition(2, AuditionMode::Solo);
    rig.daemon.audition = Some(resonance_ipc::BandAudition {
        band: 2,
        mode: AuditionMode::Solo,
    });
    rig.poll();
    rig.model.toggle_audition(2, AuditionMode::Listen);
    rig.model.toggle_audition(2, AuditionMode::Solo);
    let sent: Vec<_> = rig
        .commands()
        .into_iter()
        .map(|c| match c {
            Command::SetBandAudition { index, mode } => (index, mode),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        sent,
        [
            (Some(2), AuditionMode::Solo),
            (Some(2), AuditionMode::Listen),
            (None, AuditionMode::Solo)
        ]
    );
    assert!(!rig.model.is_dirty());
}

// ── Effects ──────────────────────────────────────────────────────────────────

#[test]
fn moving_a_disabled_effect_turns_it_on_in_one_step() {
    let mut rig = Rig::new();
    rig.model.set_effect_enabled(FxEffectId::Bass, Switch::Off);
    rig.wait(1000);
    rig.commands();
    rig.model.set_effect_intensity(FxEffectId::Bass, -3.0);
    assert_eq!(rig.commands().len(), 2);
    let bass = |rig: &Rig| rig.model.state().unwrap().effects.get(FxEffectId::Bass);
    assert!(near(bass(&rig).0, -1.0) && bass(&rig).1);
    rig.model.undo();
    assert!(!bass(&rig).1);
}

#[test]
fn resetting_effects_is_one_undo_step() {
    let mut rig = Rig::new();
    let before = rig.model.state().unwrap().effects.clone();
    rig.model.reset_effects();
    let said =
        format!("All effects are off and at zero, crossfeed too: {MODIFIER}+Z brings them back");
    assert_eq!(rig.text(), said);
    // Nothing is left to reset: nothing is said.
    rig.model.say("");
    rig.model.reset_effects();
    assert_eq!(rig.text(), "");
    assert_eq!(rig.commands().len(), 1);
    rig.model.undo();
    assert_eq!(rig.model.state().unwrap().effects, before);
    assert!(!rig.model.can_undo());
}

// ── Profiles ─────────────────────────────────────────────────────────────────

#[test]
fn saving_a_new_name_clears_dirty_only_when_confirmed() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.model.save_profile(" a/b "), Action::Started);
    assert!(rig.model.is_dirty());
    assert!(
        rig.finish(Ok(OpOutput::Done))
            .contains(Changes::PROFILE_EVENTS)
    );
    assert!(!rig.model.is_dirty());
    assert_eq!(
        rig.model.take_profile_events(),
        [ProfileEvent::Saved { name: "a_b".into() }]
    );
}

#[test]
fn a_failed_save_keeps_the_edits_unsaved_and_moves_nothing() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.model.save_and_quit("New"), Action::Started);
    let changes = rig.finish(denied());
    assert!(!changes.contains(Changes::QUIT));
    assert!(rig.model.is_dirty() && rig.model.take_profile_events().is_empty());
    assert_eq!(rig.text(), "Could not save \u{201c}New\u{201d}: no");
}

#[test]
fn edits_made_while_saving_stay_unsaved() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.model.save_profile("New"), Action::Started);
    rig.model.set_preamp(-4.0);
    rig.finish(Ok(OpOutput::Done));
    assert!(rig.model.is_dirty());
}

#[test]
fn the_overwrite_check_uses_the_name_the_daemon_would_write() {
    let mut rig = Rig::new();
    rig.daemon(DaemonEvent::Profiles {
        names: vec!["a_b".into()],
        saved: None,
    });
    let Action::Confirm(confirm) = rig.model.save_profile("  a/b.") else {
        panic!("must ask");
    };
    assert_eq!(confirm.title(), "Overwrite profile");
    assert!(
        confirm
            .body()
            .starts_with("Profile \u{201c}a_b\u{201d} already exists.")
    );
    assert!(rig.requests().is_empty());
    assert_eq!(rig.model.confirm(confirm), Action::Started);
    assert_eq!(rig.model.save_profile(" . "), Action::Refused);
}

#[test]
fn edits_from_before_the_gui_started_are_unsaved() {
    let start = |db: f64| {
        let mut rig = Rig::offline();
        rig.daemon.preamp_db += db;
        rig.poll();
        // The files come a little later than the first state.
        assert!(!rig.model.is_dirty());
        let changes = rig.daemon(DaemonEvent::Profiles {
            names: demo::profiles(),
            saved: Some(demo::saved()),
        });
        assert!(changes.contains(Changes::STATE) || db == 0.0);
        rig
    };
    assert!(!start(0.0).model.is_dirty());
    let mut rig = start(2.0);
    assert!(rig.model.is_dirty());
    assert!(matches!(rig.model.request_quit(), QuitDecision::Ask { .. }));

    // A restarted daemon plays the saved sound again.
    rig.daemon(DaemonEvent::Disconnected);
    rig.daemon = demo::state();
    rig.poll();
    assert!(!rig.model.is_dirty());
    // Whoever changes the sound, a save would write it.
    rig.daemon.preamp_db += 1.0;
    rig.poll();
    assert!(rig.model.is_dirty());
}

#[test]
fn back_at_the_saved_sound_nothing_is_unsaved() {
    let mut rig = Rig::new();
    let saved = rig.preamp();
    let agree = |rig: &Rig, dirty: bool| {
        assert_eq!(rig.model.is_dirty(), dirty);
        assert_eq!(rig.model.recent_changes().unwrap().is_empty(), !dirty);
        assert_eq!(rig.model.request_quit() == QuitDecision::Close, !dirty);
    };
    rig.model.set_preamp(-3.0);
    agree(&rig, true);
    // Neither an older snapshot nor the confirmed edit changes that.
    rig.poll();
    agree(&rig, true);
    rig.serve();
    agree(&rig, true);
    rig.model.undo();
    agree(&rig, false);
    rig.serve();
    agree(&rig, false);
    rig.model.redo();
    rig.serve();
    agree(&rig, true);
    rig.wait(1000);
    rig.model.set_preamp(saved);
    rig.serve();
    agree(&rig, false);

    // Saved, the new sound is the one to come back to.
    rig.wait(1000);
    rig.model.set_preamp(-5.0);
    rig.serve();
    let Action::Confirm(confirm) = rig.model.save_profile("Reference") else {
        panic!("must ask");
    };
    assert_eq!(rig.model.confirm(confirm), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    // The files are read again only after this snapshot.
    rig.poll();
    agree(&rig, false);
    rig.model.undo();
    agree(&rig, true);
}

#[test]
fn what_the_list_of_changes_leaves_out_is_unsaved_too() {
    let mut rig = Rig::new();
    let saved = rig.preamp();
    assert_eq!(rig.model.no_changes_text(), "No changes since last save.");
    rig.model.set_preamp(saved + 0.001);
    assert_eq!(rig.model.recent_changes(), Some(Vec::new()));
    assert!(rig.model.is_dirty());
    assert_eq!(
        rig.model.no_changes_text(),
        "Only tiny changes since last save."
    );
    rig.model.undo();
    assert!(!rig.model.is_dirty());
}

#[test]
fn an_error_stays_until_the_next_message() {
    let mut rig = Rig::new();
    rig.model.say_error("Could not do it");
    rig.wait(60_000);
    rig.model.tick();
    assert_eq!(rig.text(), "Could not do it");
    // Offline the lost connection is the news.
    rig.daemon(DaemonEvent::Reconnecting);
    assert_eq!(rig.text(), "");
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.text(), NOT_CONNECTED);
    rig.poll();
    assert_eq!(rig.text(), "");
}

#[test]
fn profiles_are_listed_without_regard_to_case() {
    let mut rig = Rig::new();
    let names = ["Bass boost", "Rumble cut", "bass-shelf", "pop"];
    rig.daemon(DaemonEvent::Profiles {
        names: names.map(str::to_owned).into(),
        saved: None,
    });
    assert_eq!(
        rig.model.profiles(),
        ["Bass boost", "bass-shelf", "pop", "Rumble cut"]
    );
}

#[test]
fn messages_name_a_file_without_its_folder() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    rig.serve();
    rig.daemon.current_preset = Some("/home/me/presets/pop.fac".into());
    rig.poll();
    assert!(
        rig.text()
            .starts_with("Loaded \u{201c}pop.fac\u{201d} over unsaved")
    );
    for (op, text) in [
        (
            Op::ExportLive {
                path: "/home/me/a.toml".into(),
            },
            "Exported to a.toml",
        ),
        (
            Op::ExportSaved {
                name: "Reference".into(),
                path: "/home/me/b.toml".into(),
            },
            "Exported \u{201c}Reference\u{201d} to b.toml",
        ),
    ] {
        rig.daemon(DaemonEvent::OpDone {
            op,
            revision: 0,
            result: Ok(OpOutput::Done),
        });
        assert_eq!(rig.text(), text);
    }
}

#[test]
fn a_name_too_long_for_a_file_is_refused_before_it_is_sent() {
    let fits = "ş".repeat(125);
    let long = format!("{fits}x");
    let mut rig = Rig::new();
    assert_eq!(rig.model.save_profile(&fits), Action::Started);
    rig.requests();
    let tries: [fn(&mut Model, &str) -> Action; 4] = [
        Model::save_profile,
        Model::save_and_quit,
        |model, name| model.rename_profile("Reference", name),
        // The copy gets a longer name.
        |model, name| model.duplicate_profile(name.trim_end_matches('x')),
    ];
    for act in tries {
        rig.model.say("");
        assert_eq!(act(&mut rig.model, &long), Action::Refused);
        assert_eq!(
            rig.text(),
            "This name is too long: the limit is 250 characters, fewer with accented or \
             non-Latin letters"
        );
    }
    // A file in another format can have a name that only just does not fit.
    let file = format!("/x/{}.fac", "a".repeat(251));
    assert_eq!(rig.model.import_preset(file.into()), Action::Refused);
    assert!(rig.requests().is_empty());
}

#[test]
fn quitting_asks_only_with_unsaved_edits_and_before_overwriting() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.request_quit(), QuitDecision::Close);
    rig.model.set_preamp(-3.0);
    let ask = QuitDecision::Ask {
        suggested_name: "Reference".into(),
        other_slot: None,
    };
    assert_eq!(rig.model.request_quit(), ask);
    let Action::Confirm(confirm) = rig.model.save_and_quit("Reference") else {
        panic!("must ask");
    };
    assert_eq!(rig.model.confirm(confirm), Action::Started);
    assert!(rig.finish(Ok(OpOutput::Done)).contains(Changes::QUIT));
    assert_eq!(rig.model.request_quit(), QuitDecision::Close);
}

#[test]
fn quitting_counts_the_unsaved_edits_left_in_the_other_slot() {
    let save = |rig: &mut Rig| {
        let Action::Confirm(confirm) = rig.model.save_profile("Reference") else {
            panic!("must ask");
        };
        assert_eq!(rig.model.confirm(confirm), Action::Started);
        rig.finish(Ok(OpOutput::Done));
        rig.file_of("Reference");
        rig.poll();
    };
    let ask = |other_slot| QuitDecision::Ask {
        suggested_name: "Reference".into(),
        other_slot,
    };

    // B keeps the saved sound, A gets an edit and is left for B.
    let mut rig = Rig::new();
    assert_eq!(rig.model.store_in_other_slot(), Action::Started);
    rig.serve();
    rig.model.set_preamp(-2.0);
    rig.serve();
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert!(!rig.model.is_dirty());
    assert_eq!(rig.model.request_quit(), QuitDecision::AskSlot(AbSlot::A));
    // With an edit in B too, the save that is offered leaves A's out.
    rig.wait(1000);
    rig.model.set_preamp(-5.0);
    rig.serve();
    assert_eq!(rig.model.request_quit(), ask(Some(AbSlot::A)));
    // Back in A it is the other way round, and a save leaves B's.
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -2.0));
    assert_eq!(rig.model.request_quit(), ask(Some(AbSlot::B)));
    save(&mut rig);
    assert_eq!(rig.model.request_quit(), QuitDecision::AskSlot(AbSlot::B));
    // What the daemon keeps in a slot after a restart is not known.
    rig.daemon(DaemonEvent::Disconnected);
    rig.poll();
    assert_eq!(rig.model.request_quit(), QuitDecision::Close);

    // The saved sound kept to compare with is no edit, also once the file holds another.
    let mut rig = Rig::new();
    assert_eq!(rig.model.store_in_other_slot(), Action::Started);
    rig.serve();
    rig.model.set_preamp(-2.0);
    rig.serve();
    assert_eq!(rig.model.request_quit(), ask(None));
    save(&mut rig);
    assert_eq!(rig.model.request_quit(), QuitDecision::Close);

    // Nor is a copy of an edit that was saved from the other slot since.
    let mut rig = Rig::new();
    rig.model.set_preamp(-2.0);
    rig.serve();
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert_eq!(rig.model.request_quit(), ask(Some(AbSlot::A)));
    save(&mut rig);
    assert_eq!(rig.model.request_quit(), QuitDecision::Close);
}

#[test]
fn a_failed_load_does_not_clear_dirty() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.finish(denied());
    assert!(rig.model.is_dirty());
    assert_eq!(rig.model.current_profile(), Some("Reference"));
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    assert!(!rig.model.is_dirty());
    assert_eq!(rig.model.current_profile(), Some("Late Night"));
}

#[test]
fn a_load_is_announced_once_whoever_made_it() {
    let mut rig = Rig::new();
    // The profile loaded before the GUI started is not news.
    assert!(rig.model.take_profile_events().is_empty());
    let activated = |name: &str, load| {
        let name = name.into();
        [ProfileEvent::Activated { name, load }]
    };
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    rig.daemon.current_preset = Some("Late Night".into());
    rig.poll();
    assert_eq!(rig.model.take_profile_events(), activated("Late Night", 1));
    rig.daemon.current_preset = Some("Bass Heavy".into());
    assert!(rig.poll().contains(Changes::PROFILE_EVENTS));
    assert_eq!(rig.model.take_profile_events(), activated("Bass Heavy", 2));
}

#[test]
fn undo_after_a_load_brings_the_edits_back() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    rig.serve();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -9.0) && !rig.model.can_redo());
    rig.model.undo();
    rig.serve();
    assert!(near(rig.preamp(), -3.0));
}

/// The profile the chain belongs to, and whether it has unsaved edits.
fn belongs(rig: &Rig) -> (Option<&str>, bool) {
    (rig.model.current_profile(), rig.model.is_dirty())
}

#[test]
fn undo_and_redo_across_a_load_bring_back_the_profile_and_its_unsaved_mark() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    rig.serve();
    for name in ["Late Night", "Bass Heavy"] {
        assert_eq!(rig.model.load_profile(name), Action::Started);
        rig.serve();
    }
    rig.model.undo();
    rig.serve();
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    rig.model.undo();
    rig.serve();
    // The daemon still names the profile it loaded last.
    rig.poll();
    assert!(near(rig.preamp(), -3.0));
    assert_eq!(belongs(&rig), (Some("Reference"), true));
    let QuitDecision::Ask { suggested_name, .. } = rig.model.request_quit() else {
        panic!("must ask");
    };
    assert_eq!(suggested_name, "Reference");
    rig.model.redo();
    rig.serve();
    assert!(near(rig.preamp(), -9.0));
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
}

#[test]
fn undo_across_an_import_or_a_device_switch_brings_back_the_profile() {
    let mut rig = Rig::new();
    assert_eq!(
        rig.model.import_preset("/x/Rock.fac".into()),
        Action::Started
    );
    rig.finish(Ok(OpOutput::Imported("Rock".into())));
    rig.model.undo();
    assert_eq!(belongs(&rig), (Some("Reference"), false));

    rig.model.set_preamp(-3.0);
    rig.requests();
    rig.daemon.preamp_db = -7.0;
    rig.loaded_elsewhere("Bass Heavy");
    assert_eq!(belongs(&rig), (Some("Bass Heavy"), false));
    rig.model.undo();
    assert_eq!(belongs(&rig), (Some("Reference"), true));
}

#[test]
fn a_renamed_profile_is_loaded_again_only_when_that_changes_nothing() {
    let rename = |rig: &mut Rig| {
        let action = rig.model.rename_profile("Reference", "Ref");
        assert_eq!(action, Action::Started);
        rig.finish(Ok(OpOutput::Done));
        rig.commands()
    };
    let load = Command::LoadProfile { name: "Ref".into() };
    let mut rig = Rig::new();
    assert_eq!(rename(&mut rig), [load]);
    rig.model.profiles.push("Ref".into());
    rig.daemon.current_preset = Some("Ref".into());
    rig.poll();
    assert_eq!(belongs(&rig), (Some("Ref"), false));
    assert!(!rig.model.can_undo());

    let mut edited = Rig::new();
    edited.model.set_preamp(-3.0);
    edited.serve();
    assert_eq!(rename(&mut edited), []);
    // The edits stay on top once the file is known under its new name. Killed after that,
    // the GUI comes back to the same profile.
    edited.poll();
    assert!(edited.asked_nothing());
    let file = edited.model.saved.remove("Reference").unwrap();
    edited.model.saved.insert("Ref".into(), file);
    edited.model.profiles.push("Ref".into());
    edited.poll();
    edited.serve();
    assert_eq!(edited.daemon.current_preset.as_deref(), Some("Ref"));
    assert!(near(edited.preamp(), -3.0) && edited.asked_nothing());
    edited.restart_gui();
    assert_eq!(belongs(&edited), (Some("Ref"), true));
    // Changed from the command line.
    let mut changed = Rig::new();
    changed.daemon.preamp_db = -3.0;
    changed.poll();
    assert_eq!(rename(&mut changed), []);
    let mut other = Rig::new();
    assert_eq!(other.model.load_profile("Late Night"), Action::Started);
    other.serve();
    assert_eq!(rename(&mut other), []);
}

#[test]
fn a_load_over_unsaved_changes_says_how_to_get_them_back() {
    let hint = |text: &str| text.contains(" over unsaved changes: ") && text.contains("+Z ");
    let mut rig = Rig::new();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    assert_eq!(rig.text(), "Loaded \u{201c}Late Night\u{201d}");
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.model.load_profile("Bass Heavy"), Action::Started);
    rig.serve();
    assert!(hint(rig.text()), "{}", rig.text());

    // An output switch that loads a profile speaks up only when it costs something.
    rig.model.set_preamp(-3.0);
    rig.requests();
    rig.model.say("");
    rig.loaded_elsewhere("Late Night");
    assert!(hint(rig.text()), "{}", rig.text());
    rig.model.say("");
    rig.loaded_elsewhere("Bass Heavy");
    assert_eq!(rig.text(), "");
}

#[test]
fn undo_after_a_load_knows_what_happened_to_the_profile_meanwhile() {
    let away = |then: fn(&mut Model) -> Action| {
        let mut rig = Rig::new();
        assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
        rig.serve();
        let action = match then(&mut rig.model) {
            Action::Confirm(confirm) => rig.model.confirm(confirm),
            action => action,
        };
        assert_eq!(action, Action::Started);
        rig.finish(Ok(OpOutput::Done));
        rig.model.profiles.push("Ref".into());
        rig.model.undo();
        rig
    };
    let renamed = away(|model| model.rename_profile("Reference", "Ref"));
    assert_eq!(belongs(&renamed), (Some("Ref"), false));
    let deleted = away(|model| model.delete_profile("Reference"));
    assert_eq!(belongs(&deleted), (None, false));
    // Its file holds another sound now.
    let replaced = away(|model| model.save_profile("Reference"));
    assert_eq!(belongs(&replaced), (Some("Reference"), true));
}

#[test]
fn undo_after_saving_under_another_name_stays_with_that_profile() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    assert_eq!(rig.model.save_profile("Late Night 2"), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    rig.model.profiles.push("Late Night 2".into());
    rig.model.undo();
    assert_eq!(belongs(&rig), (Some("Late Night 2"), true));
}

/// The daemon names the new profile after a save; an older one keeps the old name.
#[test]
fn a_save_under_a_new_name_is_no_load() {
    for names_it in [true, false] {
        let mut rig = Rig::new();
        rig.model.set_preamp(-3.0);
        rig.serve();
        assert_eq!(rig.model.save_profile("Evening"), Action::Started);
        rig.finish(Ok(OpOutput::Done));
        if names_it {
            rig.daemon.current_preset = Some("Evening".into());
        }
        rig.model.profiles.push("Evening".into());
        rig.poll();
        rig.poll();
        assert_eq!(rig.text(), "Saved \u{201c}Evening\u{201d}");
        assert_eq!(belongs(&rig), (Some("Evening"), false));
        assert!(rig.model.trusts_profile());
        rig.model.undo();
        assert_eq!(rig.text(), "Undone: preamp");
        assert!(!rig.model.can_undo());

        // The next run of the GUI has only the daemon's word.
        rig.model.redo();
        rig.serve();
        rig.restart_gui();
        if names_it {
            assert_eq!(belongs(&rig), (Some("Evening"), false));
        } else {
            assert_eq!(belongs(&rig), (Some("Reference"), true));
        }
        assert_eq!(rig.model.trusts_profile(), names_it);
    }
}

#[test]
fn nothing_is_undone_or_saved_while_a_profile_loads() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    rig.serve();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    // Undone, its sound would go by the name of the new profile; saved, the new sound by the
    // name of the old one.
    rig.model.undo();
    assert_eq!(rig.text(), "Still loading a profile: try again");
    assert_eq!(rig.model.save_profile("New"), Action::Refused);
    assert_eq!(rig.model.load_profile("Bass Heavy"), Action::Refused);
    rig.serve();
    assert!(near(rig.preamp(), -9.0));
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    rig.model.undo();
    rig.serve();
    assert!(near(rig.preamp(), -3.0));
    assert_eq!(belongs(&rig), (Some("Reference"), true));

    // Neither a refusal nor a lost connection blocks the next try.
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.finish(denied());
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.requests();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.poll();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
}

#[test]
fn a_save_names_the_sound_it_was_asked_for() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    assert_eq!(rig.model.save_profile("Evening"), Action::Started);
    let save = rig.requests().pop();
    rig.model.undo();
    let Some(Request::Run { op, revision }) = save else {
        panic!("no save");
    };
    rig.daemon(DaemonEvent::OpDone {
        op,
        revision,
        result: Ok(OpOutput::Done),
    });
    rig.model.profiles.push("Evening".into());
    rig.daemon.current_preset = Some("Evening".into());
    rig.poll();
    assert_eq!(rig.model.current_profile(), Some("Reference"));
    rig.model.redo();
    assert_eq!(rig.model.current_profile(), Some("Evening"));
}

/// The daemon hears of the way back at once: the GUI may be killed before it can quit.
#[test]
fn the_next_run_knows_the_profile_that_undo_led_to() {
    for edit in [None, Some(-3.0)] {
        let mut rig = Rig::new();
        rig.model.set_phase(Phase::Linear);
        rig.serve();
        rig.file_of("Reference");
        rig.poll();
        if let Some(db) = edit {
            rig.model.set_preamp(db);
            rig.model.set_dither(Some(16));
            rig.serve();
        }
        let sound = ProfileSummary::from(&rig.daemon);
        assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
        rig.serve();
        rig.model.undo();
        // Shown before the daemon has done any of it.
        assert_eq!(ProfileSummary::from(rig.model.state().unwrap()), sound);
        rig.serve();
        assert_eq!(rig.daemon.current_preset.as_deref(), Some("Reference"));
        assert_eq!(ProfileSummary::from(&rig.daemon), sound);
        assert_eq!(belongs(&rig), (Some("Reference"), edit.is_some()));
        // The name is its own doing, not a load made elsewhere, which would end the redo.
        assert!(rig.model.can_redo());
        // Nothing left to say when it quits.
        rig.model.name_profile_to_daemon();
        assert!(rig.requests().is_empty());
        rig.restart_gui();
        assert_eq!(belongs(&rig), (Some("Reference"), edit.is_some()));
    }
}

#[test]
fn a_redo_before_the_daemon_names_the_way_back_stands() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    rig.model.undo();
    for command in rig.commands() {
        rig.obey(command);
    }
    rig.model.redo();
    // This snapshot names the way back, which is no load made elsewhere.
    rig.poll();
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    assert!(rig.model.can_undo() && !rig.model.can_redo());
    rig.serve();
    assert_eq!(rig.daemon.current_preset.as_deref(), Some("Late Night"));
    assert!(near(rig.preamp(), -9.0));
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    // Only its own loads are excused.
    rig.loaded_elsewhere("Reference");
    assert_eq!(rig.model.current_profile(), Some("Reference"));
}

#[test]
fn a_way_back_the_daemon_cannot_name_still_brings_the_sound() {
    let mut rig = Rig::new();
    rig.model.set_phase(Phase::Linear);
    rig.serve();
    rig.file_of("Reference");
    rig.poll();
    let sound = ProfileSummary::from(&rig.daemon);
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    rig.daemon.phase_mode_linear = false;
    rig.file_of("Late Night");
    rig.poll();
    rig.model.undo();
    // The file holds the whole sound, so loading it is all that is asked.
    let load = Command::LoadProfile {
        name: "Reference".into(),
    };
    assert_eq!(rig.commands(), std::slice::from_ref(&load));
    rig.daemon(DaemonEvent::CommandFailed {
        command: load,
        error: CommandError::Daemon("gone".into()),
    });
    rig.serve();
    assert_eq!(ProfileSummary::from(&rig.daemon), sound);
    assert_eq!(rig.model.current_profile(), Some("Reference"));
    assert!(rig.text().starts_with("Undone"), "{}", rig.text());
}

/// The daemon restores the sound and the name of its profile when it starts again. A login
/// or a reboot kills the GUI and starts both anew.
#[test]
fn the_next_run_takes_the_profile_from_a_daemon_that_started_again() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    rig.restart_daemon();
    rig.restart_gui();
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    assert!(near(rig.preamp(), -9.0) && rig.model.trusts_profile());
    assert!(rig.asked_nothing());

    // Edits that were not saved are still there, and still unsaved.
    rig.model.set_preamp(-4.0);
    rig.serve();
    rig.restart_daemon();
    rig.restart_gui();
    assert_eq!(belongs(&rig), (Some("Late Night"), true));
    assert!(near(rig.preamp(), -4.0));
    assert!(rig.asked_nothing());
}

#[test]
fn a_daemon_that_comes_up_after_the_gui_is_told_nothing() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    rig.restart_daemon();
    let saved = rig.start_gui();
    rig.daemon(DaemonEvent::Disconnected);
    rig.model.tick();
    assert_eq!(rig.model.current_profile(), None);
    rig.connect_gui(saved);
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    assert!(near(rig.preamp(), -9.0));
    assert!(rig.asked_nothing());
}

#[test]
fn a_profile_that_is_gone_by_the_next_run_is_not_named() {
    for new_name in [None, Some("Evening")] {
        let mut rig = Rig::new();
        assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
        rig.serve();
        rig.restart_daemon();
        // Deleted or renamed from the command line while the GUI was closed. The daemon
        // goes on using the old name.
        let file = rig.model.saved.remove("Late Night").unwrap();
        let renamed = new_name.map(|name| (name.to_owned(), file));
        rig.model.saved.extend(renamed);
        rig.restart_gui();
        assert_eq!(belongs(&rig), (None, false));
        assert!(near(rig.preamp(), -9.0) && rig.asked_nothing());
    }
}

/// Whatever the GUI knew, the daemon that answers says which profile plays.
#[test]
fn a_daemon_that_starts_again_under_the_gui_is_believed() {
    for event in [DaemonEvent::Reconnecting, DaemonEvent::Disconnected] {
        let mut rig = Rig::new();
        assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
        rig.serve();
        rig.model.set_preamp(-4.0);
        rig.serve();
        // It comes back with the same sound under the same name.
        rig.daemon(event);
        rig.restart_daemon();
        rig.poll();
        assert_eq!(belongs(&rig), (Some("Late Night"), true));
        assert!(rig.asked_nothing());
    }
    // One that lost its state plays without a profile.
    let mut rig = Rig::new();
    rig.daemon(DaemonEvent::Disconnected);
    rig.daemon.current_preset = None;
    rig.daemon.preamp_db = 0.0;
    rig.poll();
    assert_eq!(rig.model.current_profile(), None);
    assert!(rig.asked_nothing());
}

#[test]
fn a_switch_to_the_other_slot_names_its_profile_to_the_daemon() {
    for edit in [None, Some(-2.0)] {
        let mut rig = Rig::new();
        if let Some(db) = edit {
            rig.model.set_preamp(db);
        }
        assert_eq!(rig.model.store_in_other_slot(), Action::Started);
        rig.serve();
        let sound = ProfileSummary::from(&rig.daemon);
        assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
        rig.serve();
        assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
        rig.serve();
        rig.serve();
        assert_eq!(rig.daemon.current_preset.as_deref(), Some("Reference"));
        assert_eq!(ProfileSummary::from(&rig.daemon), sound);
        assert_eq!(belongs(&rig), (Some("Reference"), edit.is_some()));
        assert!(rig.model.can_undo() && rig.asked_nothing());
        // Killed right away, the next run still knows.
        rig.restart_daemon();
        rig.restart_gui();
        assert_eq!(belongs(&rig), (Some("Reference"), edit.is_some()));

        // Two sounds of one profile need no word.
        let mut rig = two_sounds();
        assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
        rig.serve();
        assert!(rig.asked_nothing());
    }
}

/// The daemon names "Late Night" and plays the sound of "Reference", which it cannot be told:
/// it takes a name only with a load, and the file of that profile cannot be read.
fn daemon_names_another() -> Rig {
    let mut rig = Rig::new();
    let unreadable = SavedProfile::Unreadable {
        reason: "damaged".into(),
    };
    rig.model.saved.insert("Reference".into(), unreadable);
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    rig.model.undo();
    rig.serve();
    assert_eq!(rig.model.current_profile(), Some("Reference"));
    assert_eq!(rig.daemon.current_preset.as_deref(), Some("Late Night"));
    assert!(rig.asked_nothing());
    rig
}

/// Killed, the GUI could not name it: the question stays.
#[test]
fn a_profile_only_the_daemon_names_is_not_saved_over_without_a_question() {
    let mut rig = daemon_names_another();
    rig.restart_gui();
    assert_eq!(belongs(&rig), (Some("Late Night"), true));
    assert!(!rig.model.trusts_profile());
    // Nor does the GUI vouch for that name.
    rig.model.name_profile_to_daemon();
    assert!(rig.requests().is_empty());
}

#[test]
fn an_undo_before_the_daemon_names_a_load_or_save_stands() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    rig.model.undo();
    rig.daemon.current_preset = Some("Late Night".into());
    rig.poll();
    assert_eq!(rig.model.current_profile(), Some("Reference"));
    assert!(!rig.model.can_undo());
    // Only that snapshot is excused.
    rig.loaded_elsewhere("Bass Heavy");
    rig.loaded_elsewhere("Late Night");
    assert_eq!(rig.model.current_profile(), Some("Late Night"));
}

#[test]
fn a_device_switch_is_a_load_even_if_the_daemon_names_that_profile_already() {
    let mut rig = daemon_names_another();
    rig.daemon.active_output = Some("bluez.hd660s".into());
    rig.daemon.mapped_profile = Some("Late Night".into());
    rig.daemon.preamp_db = -9.0;
    rig.poll();
    assert_eq!(rig.model.current_profile(), Some("Late Night"));
    assert!(!rig.model.is_dirty());
}

#[test]
fn a_restarted_daemon_says_what_it_loaded() {
    for event in [DaemonEvent::Reconnecting, DaemonEvent::Disconnected] {
        let mut rig = daemon_names_another();
        rig.daemon(event);
        rig.daemon.preamp_db = -9.0;
        rig.poll();
        assert_eq!(rig.model.current_profile(), Some("Late Night"));
    }
    // After a stall it still plays the sound that was brought back.
    let mut rig = daemon_names_another();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.poll();
    assert_eq!(rig.model.current_profile(), Some("Reference"));
}

#[test]
fn a_load_made_elsewhere_can_be_undone_and_is_clean() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-3.0);
    rig.requests();
    rig.daemon.preamp_db = -7.0;
    rig.loaded_elsewhere("Bass Heavy");
    assert!(near(rig.preamp(), -7.0) && !rig.model.is_dirty());
    rig.model.undo();
    assert!(near(rig.preamp(), -3.0));
}

#[test]
fn mapping_the_device_in_use_is_a_load() {
    let mut rig = Rig::new();
    rig.daemon.active_output = Some("bluez.hd660s".into());
    rig.poll();
    rig.model.set_preamp(-3.0);
    rig.model
        .map_device("bluez.wh1000xm5".into(), "Late Night".into());
    let edited = rig.finish(Ok(OpOutput::Done));
    assert!(!edited.contains(Changes::PROFILE_EVENTS) && rig.model.is_dirty());

    rig.model
        .map_device("bluez.hd660s".into(), "Late Night".into());
    rig.serve();
    assert_eq!(rig.model.current_profile(), Some("Late Night"));
    assert!(!rig.model.is_dirty() && near(rig.preamp(), -9.0));
    rig.model.undo();
    assert!(near(rig.preamp(), -3.0));
}

#[test]
fn rename_duplicate_and_delete_report_after_the_daemon_agrees() {
    let mut rig = Rig::new();
    assert_eq!(
        rig.model.rename_profile("Reference", "Ref"),
        Action::Started
    );
    assert!(rig.model.take_profile_events().is_empty());
    rig.finish(denied());
    assert!(rig.model.take_profile_events().is_empty());
    assert_eq!(
        rig.model.rename_profile("Reference", "Ref"),
        Action::Started
    );
    rig.finish(Ok(OpOutput::Done));
    let mut names = demo::profiles();
    names[0] = "Ref".into();
    rig.daemon(DaemonEvent::Profiles { names, saved: None });
    // The daemon still reports the old name; the rename must stick.
    rig.poll();
    assert_eq!(rig.model.current_profile(), Some("Ref"));

    assert_eq!(rig.model.duplicate_profile("Ref"), Action::Started);
    rig.finish(Ok(OpOutput::Done));

    let Action::Confirm(confirm) = rig.model.delete_profile("Harman 660S") else {
        panic!("must ask");
    };
    assert!(confirm.body().contains("mapped to 1 output device;"));
    assert_eq!(rig.model.confirm(confirm), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    assert_eq!(
        rig.model.take_profile_events(),
        [
            ProfileEvent::Renamed {
                from: "Reference".into(),
                to: "Ref".into()
            },
            ProfileEvent::Duplicated {
                from: "Ref".into(),
                to: "Ref copy".into()
            },
            ProfileEvent::Deleted {
                name: "Harman 660S".into()
            },
        ]
    );
    assert_eq!(rig.model.rename_profile("Ref", " Ref "), Action::Refused);
}

#[test]
fn an_import_loads_under_the_name_the_daemon_chose() {
    let mut rig = Rig::new();
    let started = rig.model.import_preset("/x/My Rock.fac".into());
    assert_eq!(started, Action::Started);
    rig.finish(Ok(OpOutput::Imported("My Rock".into())));
    assert_eq!(rig.model.current.as_deref(), Some("My Rock"));
    assert_eq!(rig.text(), "Imported \u{201c}My Rock\u{201d}");
    assert!(rig.model.can_undo());
}

#[test]
fn a_file_problem_names_the_reason_before_the_file() {
    let error = |text: &str| CommandError::Daemon(text.into());
    let mut rig = Rig::new();
    rig.model.load_convolution("/a/long/way/to/x.wav".into());
    rig.requests();
    rig.daemon(DaemonEvent::CommandFailed {
        command: Command::SetConvolutionIr {
            path: "/a/long/way/to/x.wav".into(),
        },
        error: error("open '/a/long/way/to/x.wav': Ill-formed WAVE file: no RIFF tag found"),
    });
    assert_eq!(
        rig.text(),
        "Ill-formed WAVE file: no RIFF tag found · could not load x.wav"
    );
    let import = rig.model.import_preset("/a/way/Rock.fac".into());
    assert_eq!(import, Action::Started);
    rig.finish(Err(error("missing magic header")));
    assert_eq!(
        rig.text(),
        "missing magic header · could not import Rock.fac"
    );
}

#[test]
fn an_import_never_takes_the_name_of_a_saved_profile() {
    let mut rig = Rig::new();
    rig.model.profiles.push("Rumble copy".into());
    rig.model.profiles.push("Rumble".into());
    let mut import = |path: &str| {
        rig.model.hold = Hold::Free;
        assert_eq!(rig.model.import_preset(path.into()), Action::Started);
        match rig.requests().pop() {
            Some(Request::Run {
                op: Op::Import { name, .. },
                ..
            }) => name,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(import("/x/Rock.fac").as_deref(), Some("Rock"));
    assert_eq!(
        import("/x/Late Night.fac").as_deref(),
        Some("Late Night copy")
    );
    assert_eq!(import("/x/Rumble.fac").as_deref(), Some("Rumble copy 2"));
}

#[test]
fn changes_since_the_last_save_are_listed() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.recent_changes(), Some(Vec::new()));
    rig.model.set_preamp(-3.0);
    let changes = rig.model.recent_changes().unwrap();
    assert!(matches!(changes.as_slice(), [Change::Edited { label, .. }] if label == "Preamp"));
    rig.daemon.current_preset = Some("/some/file.fac".into());
    rig.poll();
    assert_eq!(rig.model.recent_changes(), None);
}

// ── A/B slots ────────────────────────────────────────────────────────────────

/// A holds a sound at -1 dB, B one at -2 dB, and A is edited.
fn two_sounds() -> Rig {
    let mut rig = Rig::new();
    rig.model.set_preamp(-2.0);
    assert_eq!(rig.model.store_in_other_slot(), Action::Started);
    rig.wait(1000);
    rig.model.set_preamp(-1.0);
    rig.serve();
    assert_eq!(rig.model.edited_slot(), AbSlot::A);
    assert_eq!(rig.text(), "Stored in B");
    rig
}

#[test]
fn switching_slots_keeps_both_sounds() {
    let mut rig = two_sounds();
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Refused);
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    // A second click, or an edit, before the daemon has switched would hit the wrong slot.
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Refused);
    rig.model.set_preamp(5.0);
    rig.serve();
    assert_eq!(rig.model.edited_slot(), AbSlot::B);
    assert!(near(rig.preamp(), -2.0) && rig.model.is_dirty());

    // Undo leads back to A's sound, so the edits belong to A again.
    rig.model.undo();
    rig.serve();
    assert_eq!(rig.model.edited_slot(), AbSlot::A);
    assert!(near(rig.preamp(), -1.0));
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -2.0));
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -1.0));
}

#[test]
fn a_slot_keeps_the_profile_of_its_sound() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-2.0);
    assert_eq!(rig.model.store_in_other_slot(), Action::Started);
    rig.serve();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert_eq!(belongs(&rig), (Some("Reference"), true));
    assert!(rig.model.trusts_profile());
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Started);
    rig.serve();
    assert_eq!(belongs(&rig), (Some("Late Night"), false));
    rig.model.undo();
    rig.serve();
    assert_eq!(belongs(&rig), (Some("Reference"), true));

    // Renamed while the other slot plays.
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Started);
    rig.serve();
    let renamed = rig.model.rename_profile("Reference", "Ref");
    assert_eq!(renamed, Action::Started);
    rig.finish(Ok(OpOutput::Done));
    rig.model.profiles.push("Ref".into());
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert_eq!(rig.model.current_profile(), Some("Ref"));
}

#[test]
fn a_sound_from_an_unknown_slot_is_not_saved_without_a_question() {
    let mut rig = two_sounds();
    rig.restart_gui();
    assert_eq!(rig.model.load_profile("Late Night"), Action::Started);
    rig.serve();
    assert!(rig.model.trusts_profile());
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert!(!rig.model.trusts_profile());
    // The way back leads to a sound that is known.
    rig.model.undo();
    rig.serve();
    assert!(rig.model.trusts_profile());
    rig.model.redo();
    rig.serve();
    assert!(!rig.model.trusts_profile());
    assert_eq!(rig.model.save_profile("New"), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    assert!(rig.model.trusts_profile());
}

#[test]
fn an_empty_slot_starts_as_a_copy() {
    let mut rig = Rig::new();
    rig.model.set_preamp(-1.0);
    assert_eq!(rig.model.slot_content(AbSlot::B), SlotContent::Unknown);
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert_eq!(rig.text(), "B starts as a copy of A");
    assert_eq!(rig.model.edited_slot(), AbSlot::B);
    rig.wait(1000);
    rig.model.set_preamp(-2.0);
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -1.0));
}

#[test]
fn slots_the_daemon_kept_survive_a_stall_and_a_new_gui() {
    let mut rig = two_sounds();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.poll();
    assert_eq!(rig.model.slot_content(AbSlot::B), SlotContent::Unknown);
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -2.0));

    // The next run of the GUI knows that B is the edited one.
    let loaded = Loaded {
        prefs: rig.model.prefs().clone(),
        ..Loaded::default()
    };
    (rig.model, rig.workers) = Model::new(Source::Daemon, loaded, None);
    rig.poll();
    assert_eq!(rig.model.playing_slot(), AbSlot::B);
    assert_eq!(rig.model.switch_slot(AbSlot::A), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -1.0));
}

#[test]
fn a_lost_switch_changes_nothing() {
    let mut rig = two_sounds();
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.requests();
    rig.daemon(DaemonEvent::Reconnecting);
    rig.poll();
    assert_eq!(rig.model.edited_slot(), AbSlot::A);
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
}

#[test]
fn hearing_a_slot_for_a_moment_leaves_no_trace() {
    let mut rig = Rig::new();
    // Only the daemon knows that B is empty.
    assert_eq!(rig.model.start_peek(), Action::Started);
    rig.serve();
    assert_eq!(rig.text(), "B is empty: store a sound in it first");
    assert!(!rig.model.is_peeking());
    assert_eq!(rig.model.start_peek(), Action::Refused);

    // Slot A holds the sound of the file.
    let mut rig = two_sounds();
    rig.file_of("Reference");
    rig.poll();
    assert!(!rig.model.is_dirty());
    let changes = rig.model.recent_changes();
    assert_eq!(rig.model.start_peek(), Action::Started);
    rig.serve();
    assert_eq!(rig.text(), "Playing B");
    assert!(near(rig.preamp(), -2.0));
    assert_eq!(rig.model.playing_slot(), AbSlot::B);
    assert_eq!(rig.model.edited_slot(), AbSlot::A);
    assert_eq!(rig.model.recent_changes(), changes);
    assert!(!rig.model.is_dirty());

    // What plays is not the user's: nothing may change, save or replace it.
    rig.model.set_preamp(3.0);
    rig.model.undo();
    assert_eq!(rig.model.save_profile("New"), Action::Refused);
    assert_eq!(rig.model.load_profile("Late Night"), Action::Refused);
    assert_eq!(rig.text(), "Let go of Space first");
    assert!(rig.requests().is_empty());

    assert_eq!(rig.model.end_peek(), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -1.0));
    assert!(!rig.model.is_dirty() && !rig.model.is_peeking());
    assert_eq!(rig.model.playing_slot(), AbSlot::A);
    assert_eq!(rig.model.end_peek(), Action::Refused);
}

#[test]
fn a_peek_cut_off_by_a_stall_ends_with_the_right_sound() {
    let mut rig = two_sounds();
    assert_eq!(rig.model.start_peek(), Action::Started);
    rig.serve();
    rig.daemon(DaemonEvent::Reconnecting);
    assert_eq!(rig.model.end_peek(), Action::Refused);
    rig.poll();
    rig.serve();
    assert!(near(rig.preamp(), -1.0) && !rig.model.is_peeking());

    // The daemon restarted and lost the slots while B was heard.
    assert_eq!(rig.model.start_peek(), Action::Started);
    rig.serve();
    rig.stored = [None, None];
    assert_eq!(rig.model.end_peek(), Action::Started);
    rig.serve();
    assert!(near(rig.preamp(), -1.0) && !rig.model.is_peeking());
}

#[test]
fn a_profile_loaded_elsewhere_ends_a_peek() {
    let mut rig = two_sounds();
    assert_eq!(rig.model.start_peek(), Action::Started);
    rig.serve();
    rig.daemon.current_preset = Some("Bass Heavy".into());
    rig.poll();
    assert!(!rig.model.is_peeking());
    assert_eq!(rig.model.end_peek(), Action::Refused);
    assert!(rig.requests().is_empty());
}

#[test]
fn undo_after_a_switch_brings_back_phase_and_impulse_response() {
    let mut rig = two_sounds();
    let other = rig.stored[1].as_mut().unwrap();
    other.phase_mode_linear = true;
    other.convolution = Some(impulse("/b.wav"));
    assert_eq!(rig.model.switch_slot(AbSlot::B), Action::Started);
    rig.serve();
    assert!(rig.daemon.phase_mode_linear && rig.daemon.convolution.is_some());

    rig.model.undo();
    let commands = rig.commands();
    assert!(matches!(
        commands.as_slice(),
        [
            Command::ClearConvolutionIr,
            Command::ApplyState { .. },
            Command::SetPhaseMode { linear: false }
        ]
    ));
    for command in commands {
        rig.obey(command);
    }
    rig.poll();
    rig.model.redo();
    rig.serve();
    let ir = rig.daemon.convolution.as_ref().unwrap();
    assert!(rig.daemon.phase_mode_linear && ir.path == "/b.wav" && ir.enabled);
}

#[test]
fn phase_and_impulse_response_are_unsaved_edits_and_can_be_undone() {
    let mut rig = Rig::new();
    rig.model.set_phase(Phase::Linear);
    assert!(rig.model.is_dirty() && rig.model.state().unwrap().phase_mode_linear);
    rig.model.dirty = false;
    rig.wait(1000);
    rig.model.load_convolution("/x.wav".into());
    // Undone before the file was even loaded.
    rig.model.undo();
    rig.serve();
    assert!(rig.daemon.convolution.is_none() && rig.daemon.phase_mode_linear);

    rig.model.redo();
    rig.serve();
    rig.wait(1000);
    rig.model.dirty = false;
    rig.model.set_convolution_enabled(Switch::Off);
    assert!(rig.model.is_dirty());
    rig.serve();
    assert!(!rig.daemon.convolution.as_ref().unwrap().enabled);
    rig.model.undo();
    rig.serve();
    assert!(rig.daemon.convolution.as_ref().unwrap().enabled);
    rig.wait(1000);
    rig.model.dirty = false;
    rig.model.clear_convolution();
    assert!(rig.model.is_dirty());
    rig.serve();
    rig.model.undo();
    rig.model.undo();
    rig.serve();
    assert!(rig.daemon.convolution.is_none());
}

// ── Dialogs, services, preferences ───────────────────────────────────────────

/// Let the dialog's folder listing and previews finish.
fn settle(rig: &mut Rig) {
    let (tx, events) = async_channel::unbounded();
    let (jobs, rx) = mpsc::channel();
    for job in rig.workers.files.try_iter() {
        jobs.send(job).unwrap();
    }
    drop(jobs);
    browser::spawn(rx, tx).unwrap();
    while let Ok(event) = events.recv_blocking() {
        rig.model.apply_event(event);
    }
}

#[test]
fn exports_ask_before_replacing_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("Reference.toml");
    std::fs::write(&target, "").unwrap();
    let mut rig = Rig::new();
    // Not `open_dialog`: that would create the real preset folder.
    let purpose = Purpose::Export(ExportSource::Live);
    rig.model.dialog = Some(FileDialog::open_at(
        rig.model.file_jobs.clone(),
        purpose,
        "Reference".into(),
        dir.path().to_owned(),
        browser::Missing::UseParent,
    ));
    settle(&mut rig);
    let Action::Confirm(confirm) = rig.model.accept_dialog(Accept::Key) else {
        panic!("must ask");
    };
    assert_eq!(confirm.title(), "Overwrite file");
    assert!(rig.model.dialog().is_some());
    assert_eq!(rig.model.confirm(confirm), Action::Started);
    assert!(rig.model.dialog().is_none());
    let path = target.display().to_string();
    assert!(matches!(
        rig.requests().as_slice(),
        [Request::Run { op: Op::ExportLive { path: p }, .. }] if *p == path
    ));

    // The button says "Overwrite": clicking it is the answer.
    rig.model.dialog = Some(FileDialog::open_at(
        rig.model.file_jobs.clone(),
        Purpose::Export(ExportSource::Saved("Late Night".into())),
        "Reference".into(),
        dir.path().to_owned(),
        browser::Missing::UseParent,
    ));
    settle(&mut rig);
    assert_eq!(rig.model.accept_dialog(Accept::Button), Action::Started);
    rig.finish(Ok(OpOutput::Done));
    assert_eq!(
        rig.text(),
        "Exported \u{201c}Late Night\u{201d} to Reference.toml"
    );
}

fn opens_in(rig: &mut Rig, purpose: Purpose) -> PathBuf {
    rig.model.open_dialog(purpose);
    rig.model.dialog().unwrap().browser.cwd().to_owned()
}

#[test]
fn the_impulse_response_dialog_opens_next_to_the_loaded_file() {
    let mut rig = Rig::new();
    assert_eq!(opens_in(&mut rig, Purpose::LoadIr), browser::home_dir());
    rig.daemon.convolution = Some(impulse("/rooms/hall/a.wav"));
    rig.poll();
    let there = PathBuf::from("/rooms/hall");
    assert_eq!(opens_in(&mut rig, Purpose::LoadIr), there);
}

#[test]
fn each_kind_of_dialog_opens_again_where_it_was_left() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let mut rig = Rig::new();
    let first = opens_in(&mut rig, Purpose::LoadMeasurement);
    for (purpose, folder) in [
        (Purpose::LoadMeasurement, dir.path().to_owned()),
        (Purpose::LoadIr, dir.path().join("sub")),
        (Purpose::Export(ExportSource::Live), dir.path().join("sub")),
    ] {
        opens_in(&mut rig, purpose);
        // Not listed: that would create the real library folders.
        rig.workers.files.try_iter().for_each(drop);
        let dialog = rig.model.dialog_mut().unwrap();
        dialog.browser.navigate(folder);
        settle(&mut rig);
        rig.model.close_dialog();
    }
    assert_eq!(opens_in(&mut rig, Purpose::LoadMeasurement), dir.path());
    let sub = dir.path().join("sub");
    assert_eq!(opens_in(&mut rig, Purpose::LoadIr), sub);
    let saved = Purpose::Export(ExportSource::Saved("Late Night".into()));
    assert_eq!(opens_in(&mut rig, saved), sub);
    assert_eq!(opens_in(&mut rig, Purpose::ImportTarget), first);

    // A loaded impulse response is the better guess.
    rig.daemon.convolution = Some(impulse("/rooms/a.wav"));
    rig.poll();
    let rooms = PathBuf::from("/rooms");
    assert_eq!(opens_in(&mut rig, Purpose::LoadIr), rooms);
}

#[test]
fn a_picked_measurement_is_handed_over_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("m.csv"), "").unwrap();
    let mut rig = Rig::new();
    rig.model.dialog = Some(FileDialog::open_at(
        rig.model.file_jobs.clone(),
        Purpose::LoadMeasurement,
        String::new(),
        dir.path().to_owned(),
        browser::Missing::UseParent,
    ));
    settle(&mut rig);
    assert_eq!(rig.model.accept_dialog(Accept::Key), Action::Refused);
    assert_eq!(rig.model.activate_dialog_row(1), Action::Started);
    let picked = (Purpose::LoadMeasurement, dir.path().join("m.csv"));
    assert_eq!(rig.model.take_picked_file(), Some(picked));
    assert!(rig.requests().is_empty());
}

#[test]
fn one_service_action_runs_at_a_time() {
    let mut rig = Rig::new();
    rig.model.run_service(ServiceAction::Restart);
    rig.model.run_service(ServiceAction::Stop);
    let queued: Vec<_> = rig.workers.service.try_iter().collect();
    assert_eq!(queued, [ServiceRequest::Run(ServiceAction::Restart)]);
    let done = ServiceEvent::Finished {
        action: ServiceAction::Restart,
        result: Err(io::Error::other("boom")),
    };
    rig.model.apply_event(AppEvent::Service(done));
    assert_eq!(rig.model.service_busy(), None);
    let failure = rig.model.service_failure().unwrap();
    assert_eq!(failure.detail.as_deref(), Some("boom"));
    assert_eq!(rig.text(), failure.text());
    rig.model.run_service(ServiceAction::Restart);
    assert_eq!(rig.model.service_failure(), None);
}

#[test]
fn an_output_without_the_equalizer_is_set_up_when_the_user_asks() {
    let mut rig = Rig::new();
    assert_eq!(rig.model.output_setup(), None);
    // A Windows whose current output was added after the install.
    rig.model.output_probe = |id| Some(format!("{{endpoint of {id}}}"));
    rig.wait(2000);
    assert!(rig.model.tick().contains(Changes::STATUS));
    assert_eq!(rig.model.output_setup(), Some(OutputSetup::Needed));

    // One question at a time.
    rig.model.set_up_output();
    rig.model.set_up_output();
    let queued: Vec<_> = rig.workers.service.try_iter().collect();
    let endpoint = "{endpoint of alsa_output.usb-D1}".to_owned();
    assert_eq!(queued, [ServiceRequest::SetUpOutput(endpoint)]);
    assert_eq!(rig.model.output_setup(), Some(OutputSetup::Asked));

    // Declining is an answer: the button is back and nothing is reported as failed.
    let declined = io::Error::from_raw_os_error(PROMPT_DECLINED);
    rig.model
        .apply_event(AppEvent::Service(ServiceEvent::OutputSetUp(Err(declined))));
    assert_eq!(rig.model.output_setup(), Some(OutputSetup::Needed));
    assert_eq!(rig.text(), "", "nothing was said");

    // Anything else is said.
    rig.model.set_up_output();
    let failed = ServiceEvent::OutputSetUp(Err(io::Error::other("no script")));
    rig.model.apply_event(AppEvent::Service(failed));
    assert_eq!(rig.text(), "Could not set up the output: no script");
    assert_eq!(rig.model.output_setup(), Some(OutputSetup::Needed));

    // Allowed: the button rests while Windows works, and comes back if that changed nothing.
    rig.model.set_up_output();
    rig.model
        .apply_event(AppEvent::Service(ServiceEvent::OutputSetUp(Ok(()))));
    assert!(matches!(
        rig.model.output_setup(),
        Some(OutputSetup::Running(_))
    ));
    rig.model.set_up_output();
    assert_eq!(
        rig.workers.service.try_iter().count(),
        2,
        "the two asked for above"
    );
    rig.wait(31_000);
    rig.model.tick();
    assert_eq!(rig.model.output_setup(), Some(OutputSetup::Needed));

    // Set up: the next look finds nothing to do.
    rig.model.output_probe = |_| None;
    rig.wait(2000);
    rig.model.tick();
    assert_eq!(rig.model.output_setup(), None);
}

#[test]
fn a_failed_start_is_remembered_until_the_daemon_answers() {
    let mut rig = Rig::offline();
    let failed = ServiceEvent::Finished {
        action: ServiceAction::Start,
        result: Err(io::Error::other("no bus")),
    };
    rig.model.apply_event(AppEvent::Service(failed));
    let detail = |rig: &Rig| rig.model.start_failure().and_then(|f| f.detail.clone());
    assert_eq!(detail(&rig).as_deref(), Some("no bus"));
    rig.poll();
    assert_eq!(rig.model.start_failure(), None);
}

#[test]
fn start_cannot_be_pressed_while_the_launch_start_runs() {
    let mut rig = Rig::offline();
    rig.model.expect_launch_start();
    rig.model.run_service(ServiceAction::Start);
    assert_eq!(rig.workers.service.try_iter().count(), 0);
    let done = ServiceEvent::LaunchStarted(Ok(()));
    rig.model.apply_event(AppEvent::Service(done));
    assert_eq!(rig.model.service_busy(), None);
    assert!(rig.model.status().is_none());
}

#[test]
fn a_tray_setting_still_waiting_to_be_saved_is_not_read_back() {
    let mut rig = Rig::new();
    let poll = rig.model.tray().poll_secs + 1;
    rig.model.update_tray(|tray| tray.poll_secs = poll);
    rig.model.reload_tray();
    assert_eq!(rig.model.tray().poll_secs, poll);
    assert_eq!(rig.model.tray_saves, 1);
    for result in [Ok(()), Err(io::Error::other("full"))] {
        rig.model.tray_saves = 1;
        rig.model
            .apply_event(AppEvent::Service(ServiceEvent::TraySaved(result)));
        assert_eq!(rig.model.tray_saves, 0);
    }
    assert_eq!(rig.text(), "Could not save the tray settings: full");
}

#[test]
fn without_a_service_manager_the_daemon_is_stopped_directly() {
    let mut rig = Rig::new();
    let snapshot = ServiceSnapshot {
        daemon: ServiceManager::Missing,
        tray: resonance_ipc::tray::control::TrayStatus {
            running: false,
            autostart: false,
        },
    };
    rig.model
        .apply_event(AppEvent::Service(ServiceEvent::Status(snapshot)));
    rig.model.stop_daemon();
    assert!(matches!(rig.commands().as_slice(), [Command::Shutdown]));
    assert!(rig.workers.service.try_iter().next().is_none());
}

#[test]
fn hidden_but_active_features_are_named() {
    let mut rig = Rig::new();
    rig.daemon.dither_bits = Some(24);
    rig.daemon.convolution = Some(impulse("/x.wav"));
    for band in &mut rig.daemon.bands {
        band.channels = ChannelMask::ALL;
        band.slope_db_oct = 12;
        band.dynamics = None;
        band.scope = resonance_ipc::BandScope::Stereo;
    }
    rig.poll();
    rig.model.update_prefs(|p| {
        p.ui_mode = UiMode::Advanced;
        p.show_dither = true;
    });
    assert!(rig.model.shows(AdvancedFeature::Dither));
    assert_eq!(rig.model.advanced_hint().as_deref(), Some("adv: ir"));
    rig.model.update_prefs(|p| p.ui_mode = UiMode::Simple);
    assert_eq!(rig.model.advanced_hint().as_deref(), Some("adv: dither ir"));
}

#[test]
fn preferences_are_written_once_after_a_pause() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui.toml");
    let mut rig = Rig::new();
    rig.model.prefs_path = Some(path.clone());
    rig.model.update_prefs(|_| {});
    assert_eq!(rig.model.take_changes(), Changes::NONE);
    rig.model.update_prefs(|p| p.theme = "Nord".into());
    assert_eq!(rig.model.tick(), Changes::PREFS);
    assert!(!path.exists());
    rig.wait(600);
    rig.model.tick();
    assert_eq!(prefs::load(&path, &path).prefs.theme, "Nord");
}

#[test]
fn devices_show_presence_and_mapping() {
    let mut rig = Rig::new();
    rig.daemon
        .available_sinks
        .retain(|s| s != "bluez.wh1000xm5");
    rig.daemon.active_output = Some("bluez.hd660s".into());
    rig.poll();
    let rows = rig.model.devices();
    let summary: Vec<_> = rows
        .iter()
        .map(|r| (r.presence, r.profile.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        summary,
        [
            (labels::DevicePresence::Present, "Reference"),
            (labels::DevicePresence::Active, "Harman 660S"),
            (labels::DevicePresence::Absent, "Commute"),
        ]
    );
}

#[test]
fn the_demo_sends_nothing_and_keeps_edits() {
    let (mut model, workers) = Model::new(Source::Demo, Loaded::default(), None);
    model.load_demo();
    assert!(model.connection().is_connected());
    model.set_preamp(-3.0);
    model.skew += Duration::from_secs(10);
    model.tick();
    assert!(near(model.state().unwrap().preamp_db, -3.0));
    model.undo();
    model.run_service(ServiceAction::Stop);
    assert_eq!(model.save_profile("New"), Action::Refused);
    assert!(workers.requests.try_iter().next().is_none());
    assert!(workers.service.try_iter().next().is_none());
    let live = ProfileSummary::from(model.state().unwrap());
    assert_eq!(
        model.saved_profile("Reference"),
        Some(&SavedProfile::Ready(live))
    );
}
