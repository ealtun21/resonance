use super::*;
use crate::model::prefs::{Loaded, ProfileReference};
use crate::model::reference::RefOption;
use crate::model::worker::{DaemonEvent, Op, OpOutput, Request};
use crate::model::{Source, StatusKind, TEST_RUNNING, demo};
use resonance_ipc::{DaemonState, EffectsState};
use resonance_reference::reference::TargetSel;
use std::path::PathBuf;
use std::sync::mpsc;

/// A measurement file with a tilt worth correcting.
fn curve_file(dir: &tempfile::TempDir) -> PathBuf {
    let path = dir.path().join("Acme One.txt");
    let lines: Vec<String> = (0..40)
        .map(|i| {
            let hz = 20.0 * 1000f64.powf(f64::from(i) / 39.0);
            format!("{hz:.1} {:.2}", 80.0 + 6.0 * (hz / 1000.0).log10())
        })
        .collect();
    std::fs::write(&path, lines.join("\n")).unwrap();
    path
}

fn connected() -> Session {
    let mut session = Session::offline();
    connect(&mut session);
    session
}

fn connect(session: &mut Session) {
    session.connect(demo::state());
    session.apply_event(AppEvent::Daemon(DaemonEvent::Profiles {
        names: demo::profiles(),
        saved: Some(demo::saved()),
    }));
    session.settle();
    session.requests();
}

impl Session {
    fn requests(&self) -> Vec<Request> {
        let workers = self.workers.as_ref().expect("a session without workers");
        workers.requests.try_iter().collect()
    }

    fn commands(&self) -> Vec<Command> {
        self.requests()
            .into_iter()
            .filter_map(|request| match request {
                Request::Send(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    /// The one whole-chain command that was sent.
    fn sent_chain(&self) -> Snapshot {
        let commands = self.commands();
        assert_eq!(commands.len(), 1, "one command expected: {commands:?}");
        let shown = self.model.shown().unwrap();
        chain_of(commands[0].clone(), shown).expect("a whole-chain command")
    }

    /// Answer the one queued operation with success.
    fn finish(&mut self) -> Changes {
        let mut runs = self.requests().into_iter().filter_map(|r| match r {
            Request::Run { op, revision } => Some((op, revision)),
            _ => None,
        });
        let (op, revision) = runs.next().expect("no operation was queued");
        self.feed(AppEvent::Daemon(DaemonEvent::OpDone {
            op,
            revision,
            result: Ok(OpOutput::Done),
        }))
    }

    fn daemon_loads(&mut self, profile: &str) {
        let state = DaemonState {
            current_preset: Some(profile.to_owned()),
            ..demo::state()
        };
        self.connect(state);
    }

    fn feed(&mut self, event: AppEvent) -> Changes {
        self.apply_event(event);
        self.settle()
    }

    fn status_text(&self) -> Option<&str> {
        self.model.status().map(|status| status.text.as_str())
    }

    /// The measurement and the target on screen.
    fn shows(&self) -> (Option<&str>, String) {
        let reference = self.reference();
        (reference.measurement_name(), reference.target_label())
    }

    /// What `profile` remembers: its measurement and its target.
    fn remembered(&self, profile: &str) -> Option<(Option<&str>, Option<&str>)> {
        let kept = self.model.prefs().profile_reference.get(profile)?;
        Some((kept.measurement.as_deref(), kept.target.as_deref()))
    }

    /// Choose the measurement of [`curve_file`] and a target, as the user does.
    fn choose(&mut self, dir: &tempfile::TempDir, target: TargetSel) {
        self.load_measurement(&curve_file(dir));
        self.reference_mut().select_target(target);
        self.settle();
    }

    /// Choose no measurement and no target.
    fn choose_nothing(&mut self) {
        self.clear_measurement();
        self.reference_mut().select_target(TargetSel::None);
        self.settle();
    }
}

const ULTRA: &str = "PEQdB Ultra";

#[test]
fn hooks_use_the_names_of_the_settings_file() {
    let text = |value: &str| Some(value.to_owned());
    let forced = Forced::from_vars(text("Simple"), text("mixer"), text("light"));
    assert_eq!(forced.mode, Some(UiMode::Simple));
    assert_eq!(forced.page, Some(Page::Mixer));
    assert_eq!(forced.theme.as_deref(), Some("light"));
    let unknown = Forced::from_vars(text("expert"), text("eq"), None);
    assert!(unknown.is_empty());
}

#[test]
fn a_forced_look_is_never_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gui.toml");
    let start = |forced: &Forced| {
        let (model, workers) = Model::new(Source::Daemon, Loaded::default(), Some(path.clone()));
        let mut session = Session::assemble(model, ReferenceModel::in_memory(|_| {}));
        session.workers = Some(workers);
        session.force(forced);
        session
    };

    let mut session = start(&Forced {
        mode: Some(UiMode::Advanced),
        page: Some(Page::Presets),
        theme: Some("gruvbox".to_owned()),
    });
    assert_eq!(session.mode(), UiMode::Advanced);
    assert_eq!(session.page(), Page::Presets);
    assert_eq!(session.model.prefs().theme, "gruvbox");
    session.go_to(Page::Mixer);
    assert!(session.settle().contains(Changes::PREFS));
    session.shutdown();
    assert!(!path.exists());

    let mut session = start(&Forced::default());
    session.set_mode(UiMode::Advanced);
    session.shutdown();
    assert!(std::fs::read_to_string(&path).unwrap().contains("advanced"));
}

#[test]
fn the_old_reference_state_is_imported_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reference.json");
    let legacy = r#"{"enabled":true,"show_measurement":true,"normalized":false,"channel":0,
        "iem":false,"smoothing_oct":0.0416,"meas_name":"Acme One",
        "meas_left":{"points":[[20.0,80.0],[20000.0,70.0]]},"meas_right":null,
        "target_kind":0,"target_name":"","adj":[0.0,0.0,0.0,0.0]}"#;
    let start = |legacy: &str| {
        let loaded = Loaded {
            legacy_reference: Some(legacy.to_owned()),
            ..Loaded::default()
        };
        let (model, workers) = Model::new(Source::Daemon, loaded, None);
        let (reference, problem) = ReferenceModel::open(path.clone(), |_| {});
        assert!(problem.is_none());
        let mut session = Session::assemble(model, reference);
        session.workers = Some(workers);
        session.import_legacy();
        session
    };

    let mut session = start(legacy);
    assert_eq!(session.reference().measurement_name(), Some("Acme One"));
    assert!(session.status_text().is_none());
    session.shutdown();
    assert!(path.exists());

    // The state file exists now: old settings no longer replace it.
    let session = start(&legacy.replace("Acme One", "Acme Two"));
    assert_eq!(session.reference().measurement_name(), Some("Acme One"));
}

#[test]
fn settings_are_not_written_before_the_import_is_safe() {
    let dir = tempfile::tempdir().unwrap();
    let prefs = dir.path().join("gui.toml");
    let start = |reference_path: PathBuf| {
        let loaded = Loaded {
            legacy_reference: Some(
                r#"{"enabled":true,"show_measurement":true,"normalized":false,"channel":0,
                "iem":false,"smoothing_oct":0.0416,"meas_name":"Acme One",
                "meas_left":{"points":[[20.0,80.0],[20000.0,70.0]]},"meas_right":null,
                "target_kind":0,"target_name":"","adj":[0.0,0.0,0.0,0.0]}"#
                    .to_owned(),
            ),
            ..Loaded::default()
        };
        let (mut model, workers) = Model::new(Source::Daemon, loaded, Some(prefs.clone()));
        model.save_prefs_soon();
        let (reference, _) = ReferenceModel::open(reference_path, |_| {});
        let mut session = Session::assemble(model, reference);
        session.workers = Some(workers);
        session
    };

    // A file where the folder should be: the state cannot be saved.
    let mut session = start(dir.path().join("data").join("reference.json"));
    std::fs::write(dir.path().join("data"), "").unwrap();
    session.import_legacy();
    assert_eq!(session.reference().measurement_name(), Some("Acme One"));
    session.model.skew = Duration::from_secs(1);
    session.tick();
    assert!(!prefs.exists());

    let saved = dir.path().join("reference.json");
    let mut session = start(saved.clone());
    session.import_legacy();
    assert!(saved.exists());
    session.model.skew = Duration::from_secs(1);
    session.tick();
    assert!(prefs.exists());
}

#[test]
fn the_reference_state_is_saved_on_a_timer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reference.json");
    let (model, workers) = Model::new(Source::Daemon, Loaded::default(), None);
    let (reference, _) = ReferenceModel::open(path.clone(), |_| {});
    let mut session = Session::assemble(model, reference);
    session.workers = Some(workers);

    session.reference_mut().toggle(RefOption::Bounds);
    assert!(session.settle().contains(Changes::REFERENCE));
    session.tick();
    assert!(!path.exists());
    session.model.skew = SAVE_EVERY;
    session.tick();
    assert!(path.exists());
}

#[test]
fn a_profile_remembers_what_was_chosen_with_it_without_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.choose(&dir, TargetSel::Ultra);
    assert_eq!(
        session.remembered("Reference"),
        Some((Some("Acme One"), Some(ULTRA)))
    );
    assert!(!session.model.is_dirty());
    assert!(session.commands().is_empty());

    // A profile nothing was chosen with keeps what is on screen, and remembers nothing.
    session.daemon_loads("Late Night");
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
    assert_eq!(session.remembered("Late Night"), None);
    // Each of the two is a choice, and so is "none".
    session.clear_measurement();
    session.settle();
    assert_eq!(session.remembered("Late Night"), Some((None, Some(ULTRA))));
    session.reference_mut().select_target(TargetSel::None);
    session.settle();
    assert_eq!(session.remembered("Late Night"), Some((None, None)));

    // The daemon switches, as for a device the profile is mapped to.
    session.daemon_loads("Reference");
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
    // The user does.
    assert_eq!(session.model.load_profile("Late Night"), Action::Started);
    session.finish();
    assert_eq!(session.shows(), (None, "None".into()));
    assert_eq!(
        session.remembered("Reference"),
        Some((Some("Acme One"), Some(ULTRA)))
    );
}

#[test]
fn what_is_shown_without_a_profile_is_remembered_for_none() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::offline();
    session.choose(&dir, TargetSel::Ultra);
    session.connect(DaemonState {
        current_preset: None,
        ..demo::state()
    });
    session.choose_nothing();
    assert!(session.model.prefs().profile_reference.is_empty());
}

#[test]
fn the_profile_of_the_next_run_shows_what_it_remembers() {
    let dir = tempfile::tempdir().unwrap();
    let (settings, state) = (
        dir.path().join("gui.toml"),
        dir.path().join("reference.json"),
    );
    let start = || {
        let loaded = crate::model::prefs::load(&settings, &dir.path().join("app.ron"));
        let (model, workers) = Model::new(Source::Daemon, loaded, Some(settings.clone()));
        let (reference, problem) = ReferenceModel::open(state.clone(), |_| {});
        assert!(problem.is_none());
        let mut session = Session::assemble(model, reference);
        session.workers = Some(workers);
        session
    };

    let mut session = start();
    connect(&mut session);
    session.choose(&dir, TargetSel::Ultra);
    // Written at once: a kill must not leave the settings with a name and no measurement.
    assert!(state.exists());
    session.daemon_loads("Late Night");
    session.choose_nothing();
    session.shutdown();

    // The daemon went on to another profile while the program was closed.
    let mut session = start();
    assert_eq!(session.shows(), (None, "None".into()));
    // Not before the library knows the profile the daemon names.
    session.connect(demo::state());
    assert_eq!(session.shows(), (None, "None".into()));
    connect(&mut session);
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
    session.daemon_loads("Late Night");
    assert_eq!(session.shows(), (None, "None".into()));
}

#[test]
fn the_startup_profile_keeps_what_is_shown_if_it_remembers_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::offline();
    session.choose(&dir, TargetSel::Ultra);
    // "Reference" was loaded before the GUI started.
    connect(&mut session);
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
    // Seeing it is not a choice.
    session.reference_mut().toggle(RefOption::Bounds);
    session.settle();
    assert_eq!(session.remembered("Reference"), None);
}

#[test]
fn a_renamed_profile_keeps_a_copy_gets_and_a_deleted_one_drops_what_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.choose(&dir, TargetSel::Ultra);
    let chosen = Some((Some("Acme One"), Some(ULTRA)));

    assert_eq!(
        session.model.rename_profile("Reference", "Mine"),
        Action::Started
    );
    session.finish();
    assert_eq!(session.remembered("Reference"), None);
    assert_eq!(session.remembered("Mine"), chosen);
    assert!(session.reference().has_profile_measurement("Mine"));
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));

    assert_eq!(session.model.duplicate_profile("Mine"), Action::Started);
    session.finish();
    assert_eq!(session.remembered("Mine copy"), chosen);
    assert_eq!(session.remembered("Mine"), chosen);

    session.daemon_loads("Late Night");
    session.choose_nothing();
    session.daemon_loads("Mine copy");
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));

    let Action::Confirm(delete) = session.model.delete_profile("Mine") else {
        panic!("a delete asks first");
    };
    assert_eq!(session.model.confirm(delete), Action::Started);
    session.finish();
    assert_eq!(session.remembered("Mine"), None);
    assert!(!session.reference().has_profile_measurement("Mine"));
    assert_eq!(session.remembered("Mine copy"), chosen);
}

#[test]
fn what_is_remembered_but_gone_keeps_the_graph_and_is_said_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.choose(&dir, TargetSel::Ultra);
    session.model.update_prefs(|prefs| {
        let lost = ProfileReference {
            measurement: Some("Lost".into()),
            target: Some("Removed".into()),
        };
        prefs.profile_reference.insert("Late Night".into(), lost);
    });

    // Not over another message: it waits for the next time.
    session.model.say("something else");
    session.daemon_loads("Late Night");
    assert_eq!(session.status_text(), Some("something else"));
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
    // What is kept on screen was not chosen: the profile still remembers its own.
    assert_eq!(
        session.remembered("Late Night"),
        Some((Some("Lost"), Some("Removed")))
    );

    let come_back = |session: &mut Session, later: u64| {
        session.daemon_loads("Reference");
        session.model.skew = Duration::from_secs(later);
        session.tick();
        assert_eq!(session.status_text(), None);
        session.daemon_loads("Late Night");
        assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
    };
    come_back(&mut session, 60);
    assert_eq!(
        session.status_text(),
        Some(
            "The measurement \u{201c}Lost\u{201d} and the target \u{201c}Removed\u{201d} remembered for \u{201c}Late Night\u{201d} are \
             gone: the graph stays as it is"
        )
    );
    assert_eq!(
        session.model.status().map(|s| s.kind),
        Some(StatusKind::Info)
    );
    come_back(&mut session, 120);
    assert_eq!(session.status_text(), None);
}

#[test]
fn a_save_remembers_what_is_shown_for_the_saved_profile() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.choose(&dir, TargetSel::Ultra);
    session.daemon_loads("Late Night");
    session.choose_nothing();
    session.daemon_loads("Reference");

    // The name is stored the way the daemon cleans it.
    assert_eq!(session.model.save_profile("Night/1"), Action::Started);
    assert!(session.finish().contains(Changes::REFERENCE));
    assert_eq!(
        session.remembered("Night_1"),
        Some((Some("Acme One"), Some(ULTRA)))
    );
    session.daemon_loads("Late Night");
    assert_eq!(session.shows(), (None, "None".into()));
    session.daemon_loads("Night_1");
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
}

#[test]
fn undo_across_a_load_brings_back_what_was_shown_then() {
    let dir = tempfile::tempdir().unwrap();
    // Shown with "Reference", which it was not chosen with.
    let mut session = Session::offline();
    session.load_measurement(&curve_file(&dir));
    connect(&mut session);
    session.model.update_prefs(|prefs| {
        let nothing = ProfileReference::default();
        prefs.profile_reference.insert("Bass Heavy".into(), nothing);
    });

    session.daemon_loads("Bass Heavy");
    assert_eq!(session.shows(), (None, "None".into()));
    session.model.undo();
    session.settle();
    assert_eq!(session.model.current_profile(), Some("Reference"));
    assert_eq!(session.shows(), (Some("Acme One"), "None".into()));
    // The way back is not a choice.
    assert_eq!(session.remembered("Reference"), None);
    session.model.redo();
    session.settle();
    assert_eq!(session.model.current_profile(), Some("Bass Heavy"));
    assert_eq!(session.shows(), (None, "None".into()));

    // Within one profile a measurement is not an undo step.
    session.model.set_preamp(-3.0);
    session.load_measurement(&curve_file(&dir));
    session.model.undo();
    session.settle();
    assert_eq!(session.reference().measurement_name(), Some("Acme One"));
}

#[test]
fn a_save_is_handled_before_the_switch_that_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.choose(&dir, TargetSel::Ultra);
    session.daemon_loads("Late Night");
    session.choose_nothing();
    session.daemon_loads("Reference");

    session.model.profile_events = vec![
        ProfileEvent::Activated {
            name: "Late Night".to_owned(),
            load: 7,
        },
        ProfileEvent::Saved {
            name: "Mine".to_owned(),
        },
    ];
    session.model.changes |= Changes::PROFILE_EVENTS;
    session.settle();
    assert_eq!(session.shows(), (None, "None".into()));
    assert_eq!(
        session.remembered("Mine"),
        Some((Some("Acme One"), Some(ULTRA)))
    );
    assert_eq!(session.remembered("Late Night"), Some((None, None)));
}

#[test]
fn a_picked_measurement_file_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.model.picked = Some((Purpose::LoadMeasurement, curve_file(&dir)));
    session.model.changes |= Changes::FILES;
    let changes = session.settle();
    assert!(changes.contains(Changes::REFERENCE | Changes::PREFS));
    assert_eq!(session.reference().measurement_name(), Some("Acme One"));
    assert_eq!(
        session.remembered("Reference"),
        Some((Some("Acme One"), None))
    );
    assert!(!session.model.is_dirty());

    session.model.picked = Some((Purpose::LoadMeasurement, dir.path().join("missing.txt")));
    session.model.changes |= Changes::FILES;
    assert!(session.settle().contains(Changes::STATUS));
    assert_eq!(
        session.model.status().map(|s| s.kind),
        Some(StatusKind::Error)
    );
}

#[test]
fn a_fit_is_one_undo_step_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let (events, fitted) = mpsc::channel();
    let (model, workers) = Model::new(Source::Daemon, Loaded::default(), None);
    let reference = ReferenceModel::in_memory(move |event| events.send(event).unwrap());
    let mut session = Session::assemble(model, reference);
    session.workers = Some(workers);
    session.connect(demo::state());
    session.requests();

    session.auto_eq();
    assert_eq!(session.status_text(), Some("Load a measurement first"));
    session.load_measurement(&curve_file(&dir));
    session.reference_mut().select_target(TargetSel::Ultra);
    session.auto_eq();
    assert_eq!(session.status_text(), Some("Auto-EQ: fitting…"));
    assert!(session.reference().is_fitting());

    let event = fitted.recv_timeout(Duration::from_secs(120)).unwrap();
    session.start_listening_test();
    assert!(session.listening_test().is_none());
    let changes = session.feed(AppEvent::Reference(event));
    assert!(changes.contains(Changes::REFERENCE | Changes::STATE | Changes::STATUS));
    let fit = session.sent_chain();
    assert!(fit.enabled && !fit.bands.is_empty());
    assert_eq!(
        session.status_text(),
        Some(format!("Auto-EQ: fitted {} bands", fit.bands.len()).as_str())
    );

    // An edit right after the fit does not merge into its step.
    session.model.set_preamp(-3.0);
    session.requests();
    session.model.undo();
    assert_eq!(session.sent_chain().bands, fit.bands);
    session.model.undo();
    assert_eq!(session.sent_chain().bands, demo::state().bands);
}

#[test]
fn a_tune_says_that_it_replaced_the_tuning_from_before() {
    let replaced = tuned_note("Acme One", true);
    assert!(replaced.starts_with("Tuned for Acme One. This replaced the tuning you had"));
    assert!(replaced.ends_with("+Z brings it back"));
    assert_eq!(tuned_note("Acme One", false), "Tuned for Acme One");
}

#[test]
fn a_fit_that_ends_while_reconnecting_is_not_reported_as_applied() {
    let dir = tempfile::tempdir().unwrap();
    let (events, fitted) = mpsc::channel();
    let (model, workers) = Model::new(Source::Daemon, Loaded::default(), None);
    let reference = ReferenceModel::in_memory(move |event| events.send(event).unwrap());
    let mut session = Session::assemble(model, reference);
    session.workers = Some(workers);
    session.connect(demo::state());
    session.load_measurement(&curve_file(&dir));
    session.reference_mut().select_target(TargetSel::Ultra);
    session.auto_eq();
    let event = fitted.recv_timeout(Duration::from_secs(120)).unwrap();
    session.feed(AppEvent::Daemon(DaemonEvent::Reconnecting));
    session.feed(AppEvent::Reference(event));
    assert_eq!(
        session.status_text(),
        Some("The sound engine is not connected")
    );
}

#[test]
fn tone_sliders_edit_their_own_bands() {
    let mut session = Session::sample();
    let others = session.model.state().unwrap().bands.len();
    session.model.begin_gesture();
    session.set_tone(ToneSlot::Air, 2.0, EditPhase::Live);
    session.set_tone(ToneSlot::Air, 3.0, EditPhase::Live);
    session.set_tone(ToneSlot::Air, 3.0, EditPhase::Commit);
    session.model.end_gesture();
    assert!((session.tone().get(ToneSlot::Air) - 3.0).abs() < 1e-9);
    assert_eq!(session.model.state().unwrap().bands.len(), others + 1);
    assert!(session.settle().contains(Changes::STATE));

    // The whole drag is one step.
    session.model.undo();
    assert_eq!(session.model.state().unwrap().bands.len(), others);
    assert!(!session.model.can_undo());

    session.use_starting_point(StartingPoint::Warm);
    assert_eq!(
        StartingPoint::matching(&session.tone()),
        Some(StartingPoint::Warm)
    );
    session.model.undo();
    assert_eq!(session.model.state().unwrap().bands.len(), others);
}

/// The loudest point of bands that act on every channel.
fn peak(bands: &[BandState]) -> f64 {
    use crate::curve::{Response, ViewRange};
    Response::of(bands, 48_000.0)
        .trace(ViewRange::FULL, 1000)
        .into_iter()
        .fold(f64::NEG_INFINITY, |peak, (_, db)| peak.max(db))
}

/// Connected, without any bands or effects.
fn flat(preamp_db: f64) -> Session {
    let mut session = Session::offline();
    session.connect(DaemonState {
        preamp_db,
        bands: Vec::new(),
        effects: EffectsState::default(),
        ..demo::state()
    });
    // With the files known, being back at the start is seen as such.
    session.apply_event(AppEvent::Daemon(DaemonEvent::Profiles {
        names: demo::profiles(),
        saved: Some(demo::saved()),
    }));
    session.requests();
    session
}

fn preamp(session: &Session) -> f64 {
    session.model.state().unwrap().preamp_db
}

#[test]
fn a_fit_gets_room_for_what_rises_above_the_graph() {
    let mut session = flat(0.0);
    // A treble shelf, with the preamp that fits what the graph shows of it.
    let bands = vec![ToneSlot::Air.band(6.0)];
    let own_db = -peak(&bands);
    let fit = session.with_headroom(Command::ApplyState {
        preamp_db: own_db,
        enabled: true,
        bands: bands.clone(),
        effects: EffectsState::default(),
    });
    let Command::ApplyState { preamp_db, .. } = fit else {
        panic!("another command: {fit:?}");
    };
    let top = crate::curve::Response::of(&bands, 48_000.0).db_at(24_000.0);
    assert!(own_db + top > 0.2, "the shelf goes on rising");
    assert!(preamp_db + top <= 0.011 && preamp_db + top > -0.1);
}

#[test]
fn a_tone_drag_takes_the_preamp_along_in_one_step() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let mut session = flat(0.0);
    session.model.begin_gesture();
    session.set_tone(ToneSlot::Voice, 2.0, EditPhase::Live);
    // Adding the band and making room for it is one command.
    near(session.sent_chain().preamp_db, -2.0);
    session.set_tone(ToneSlot::Voice, 6.0, EditPhase::Live);
    assert!(matches!(
        session.commands().as_slice(),
        [Command::SetPreamp { .. }, Command::SetBand { .. }]
    ));
    near(preamp(&session), -6.0);
    // Back within the same drag, the preamp comes back too.
    session.set_tone(ToneSlot::Voice, 3.0, EditPhase::Live);
    assert!(matches!(
        session.commands().as_slice(),
        [Command::SetBand { .. }, Command::SetPreamp { .. }]
    ));
    assert_eq!(session.status_text(), None);
    session.set_tone(ToneSlot::Voice, 3.0, EditPhase::Commit);
    session.model.end_gesture();
    near(preamp(&session), -3.0);
    assert_eq!(
        session.status_text(),
        Some("Preamp lowered to \u{2212}3.0 dB to avoid clipping")
    );

    // A new drag down gives back what the first one took.
    session.model.begin_gesture();
    session.set_tone(ToneSlot::Voice, 1.0, EditPhase::Live);
    session.set_tone(ToneSlot::Voice, 1.0, EditPhase::Commit);
    session.model.end_gesture();
    near(preamp(&session), -1.0);
    assert_eq!(
        session.status_text(),
        Some("Preamp back up to \u{2212}1.0 dB: there is room again")
    );

    session.model.undo();
    session.model.undo();
    near(preamp(&session), 0.0);
    assert!(session.model.state().unwrap().bands.is_empty());
    assert!(!session.model.can_undo());
}

#[test]
fn the_guard_gives_back_what_it_took_and_no_more() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let mut session = flat(-1.0);
    session.use_starting_point(StartingPoint::BassBoost);
    let boosted = preamp(&session);
    assert!(boosted < -5.0);
    // A quieter sound gets back what it leaves free, up to the preamp from before.
    session.use_starting_point(StartingPoint::Warm);
    let warm = preamp(&session);
    let bands = session.model.state().unwrap().bands.clone();
    assert!(warm > boosted + 1.0 && warm + peak(&bands) <= 0.011 && warm + peak(&bands) > -0.1);
    assert!(
        session
            .status_text()
            .unwrap()
            .starts_with("Preamp back up to")
    );
    session.use_starting_point(StartingPoint::Flat);
    near(preamp(&session), -1.0);

    // Undo leads back to a preamp the guard had set: it still knows how much of it is its own.
    session.model.undo();
    near(preamp(&session), warm);
    session.set_tone(ToneSlot::Rumble, 0.0, EditPhase::Commit);
    assert!(preamp(&session) > warm);
    session.use_starting_point(StartingPoint::Flat);
    near(preamp(&session), -1.0);
}

#[test]
fn a_preamp_from_the_user_or_a_profile_is_never_raised() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let mut session = flat(0.0);
    session.use_starting_point(StartingPoint::BassBoost);
    let boosted = preamp(&session);
    // Set by hand, even to the very value the guard chose.
    session.model.set_preamp(boosted - 2.0);
    session.model.set_preamp(boosted);
    session.use_starting_point(StartingPoint::Warm);
    near(preamp(&session), boosted);
    session.model.set_preamp(-12.0);
    session.use_starting_point(StartingPoint::Flat);
    near(preamp(&session), -12.0);
    assert!(!session.status_text().unwrap().contains("back up"));

    // The same sound, loaded as a profile: its preamp is the profile's.
    let mut session = flat(0.0);
    session.use_starting_point(StartingPoint::BassBoost);
    session.requests();
    let loaded = DaemonState {
        current_preset: Some(demo::profiles()[1].clone()),
        ..session.model.state().unwrap().clone()
    };
    session.connect(loaded);
    session.use_starting_point(StartingPoint::Flat);
    near(preamp(&session), boosted);
}

/// Connected in the given mode to a band of +12 dB with a preamp of -4 dB.
fn hot(mode: UiMode) -> Session {
    let mut session = connected();
    session.set_mode(mode);
    session.connect(hot_state(None));
    session.requests();
    session
}

fn hot_state(profile: Option<&str>) -> DaemonState {
    DaemonState {
        preamp_db: -4.0,
        bands: vec![ToneSlot::Voice.band(12.0)],
        effects: EffectsState::default(),
        current_preset: profile.map(str::to_owned),
        ..demo::state()
    }
}

#[test]
fn a_sound_that_can_clip_is_named_with_the_preamp_that_fits() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    for mode in [UiMode::Advanced, UiMode::Simple] {
        let mut session = hot(mode);
        let risk = session.clip_risk().expect("8 dB over");
        near(risk.over_db, 8.0);
        near(risk.preamp_db, -12.0);
        // Nothing moves the preamp until the user says so.
        session.settle();
        assert!(session.commands().is_empty());
        session.fit_preamp();
        assert_eq!(
            session.commands(),
            [Command::SetPreamp { db: -12.0 }],
            "{mode:?}"
        );
        assert_eq!(session.clip_risk(), None);
        session.model.undo();
        near(preamp(&session), -4.0);

        // With the power off nothing plays that could clip.
        session.model.set_power(Switch::Off);
        assert_eq!(session.clip_risk(), None);
    }
    assert_eq!(flat(6.0).clip_risk().map(|risk| risk.preamp_db), Some(0.0));
    assert_eq!(flat(0.0).clip_risk(), None);
}

/// Open `profile` from here; the daemon answers with the hot sound.
fn open_hot(session: &mut Session, profile: &str) {
    assert_eq!(session.model.load_profile(profile), Action::Started);
    session.finish();
    session.requests();
    session.feed(AppEvent::Daemon(DaemonEvent::State(Box::new(hot_state(
        Some(profile),
    )))));
}

#[test]
fn a_hot_profile_opened_in_simple_mode_is_turned_down_at_once() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let mut session = connected();
    session.set_mode(UiMode::Simple);
    open_hot(&mut session, "Late Night");
    assert_eq!(session.commands(), [Command::SetPreamp { db: -12.0 }]);
    near(preamp(&session), -12.0);
    assert_eq!(
        session.status_text(),
        Some("Preamp lowered to \u{2212}12.0 dB to avoid clipping")
    );
    assert_eq!(session.clip_risk(), None);
    // A quieter sound gets the profile's own preamp back, and no more.
    session.set_tone(ToneSlot::Voice, 0.0, EditPhase::Commit);
    near(preamp(&session), -4.0);
    // Undoing the load undoes its turning down.
    session.model.undo();
    session.model.undo();
    near(preamp(&session), demo::state().preamp_db);
    assert!(!session.model.can_undo());
}

#[test]
fn a_hot_profile_keeps_its_preamp_in_advanced_mode_and_when_loaded_elsewhere() {
    let mut session = connected();
    session.set_mode(UiMode::Advanced);
    open_hot(&mut session, "Late Night");
    assert!(session.commands().is_empty());
    assert!(session.clip_risk().is_some());

    let mut session = connected();
    session.set_mode(UiMode::Simple);
    session.connect(hot_state(Some("Late Night")));
    session.settle();
    assert!(session.commands().is_empty());
    assert!(session.clip_risk().is_some());
}

#[test]
fn effects_give_the_preamp_back_as_well() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let mut session = flat(-2.0);
    session.model.begin_gesture();
    session.set_effect_intensity(FxEffectId::Bass, 1.0);
    session.end_effect_gesture();
    near(preamp(&session), -15.0);
    // A new drag back down.
    session.model.begin_gesture();
    session.set_effect_intensity(FxEffectId::Bass, 0.4);
    session.end_effect_gesture();
    near(preamp(&session), -6.0);
    assert_eq!(
        session.status_text(),
        Some("Preamp back up to \u{2212}6.0 dB: there is room again")
    );
    session.requests();
    session.set_effect_enabled(FxEffectId::Bass, Switch::Off);
    assert!(matches!(
        session.commands().as_slice(),
        [Command::SetEffectEnabled { .. }, Command::SetPreamp { .. }]
    ));
    near(preamp(&session), -2.0);
    session.set_effect_enabled(FxEffectId::Bass, Switch::On);
    near(preamp(&session), -6.0);
    // Reset is one command and one undo step.
    session.requests();
    session.reset_effects();
    near(session.sent_chain().preamp_db, -2.0);
    let said = session.status_text().unwrap();
    assert!(
        said.starts_with("All effects are off and at zero"),
        "{said}"
    );
    assert!(said.ends_with("Preamp back up to \u{2212}2.0 dB: there is room again"));
    session.model.undo();
    near(preamp(&session), -6.0);
    assert!(session.model.state().unwrap().effects.bass_enabled);
}

#[test]
fn an_effect_drag_takes_the_preamp_along_in_one_step() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    let mut session = flat(0.0);
    session.model.begin_gesture();
    session.set_effect_intensity(FxEffectId::Bass, 0.5);
    // Room first, then the boost.
    assert!(matches!(
        session.commands().as_slice(),
        [
            Command::SetPreamp { .. },
            ..,
            Command::SetEffectIntensity { .. }
        ]
    ));
    near(preamp(&session), -7.5);
    session.set_effect_intensity(FxEffectId::Bass, 1.0);
    near(preamp(&session), -15.0);
    // Back within the same drag, the preamp comes back too, after the effect.
    session.set_effect_intensity(FxEffectId::Bass, 0.2);
    assert!(matches!(
        session.commands().as_slice(),
        [
            ..,
            Command::SetEffectIntensity { .. },
            Command::SetPreamp { .. }
        ]
    ));
    assert_eq!(session.status_text(), None);
    session.end_effect_gesture();
    near(preamp(&session), -3.0);
    assert_eq!(
        session.status_text(),
        Some("Preamp lowered to \u{2212}3.0 dB to avoid clipping")
    );

    session.model.undo();
    near(preamp(&session), 0.0);
    assert_eq!(
        session.model.state().unwrap().effects,
        EffectsState::default()
    );
    assert!(!session.model.can_undo());
}

#[test]
fn switching_an_effect_on_makes_room_for_it_in_the_same_step() {
    let mut session = Session::offline();
    session.connect(DaemonState {
        preamp_db: -2.0,
        bands: Vec::new(),
        effects: EffectsState {
            bass_intensity: 0.4,
            fidelity_intensity: 0.5,
            fidelity_enabled: true,
            ..EffectsState::default()
        },
        ..demo::state()
    });
    session.requests();
    session.set_effect_enabled(FxEffectId::Bass, Switch::On);
    assert!(matches!(
        session.commands().as_slice(),
        [Command::SetPreamp { .. }, Command::SetEffectEnabled { .. }]
    ));
    assert!((preamp(&session) + 6.0).abs() < 1e-9);
    // What the preamp cannot answer for is named.
    assert_eq!(
        session.status_text(),
        Some("Preamp lowered to \u{2212}6.0 dB to avoid clipping. Fidelity can still clip")
    );
    session.model.undo();
    assert!((preamp(&session) + 2.0).abs() < 1e-9 && !session.model.can_undo());
    assert!(!session.model.state().unwrap().effects.bass_enabled);
}

#[test]
fn in_advanced_mode_an_effect_leaves_the_preamp_alone() {
    let mut session = flat(0.0);
    session.set_mode(UiMode::Advanced);
    session.model.begin_gesture();
    session.set_effect_intensity(FxEffectId::Bass, 1.0);
    session.end_effect_gesture();
    session.set_effect_enabled(FxEffectId::Bass, Switch::Off);
    session.set_effect_enabled(FxEffectId::Bass, Switch::On);
    assert!(preamp(&session).abs() < 1e-9);
    assert!(
        !session
            .commands()
            .iter()
            .any(|command| matches!(command, Command::SetPreamp { .. }))
    );
}

#[test]
fn a_fit_leaves_room_for_the_bass_effect() {
    let dir = tempfile::tempdir().unwrap();
    let (events, fitted) = mpsc::channel();
    let (model, workers) = Model::new(Source::Daemon, Loaded::default(), None);
    let reference = ReferenceModel::in_memory(move |event| events.send(event).unwrap());
    let mut session = Session::assemble(model, reference);
    session.workers = Some(workers);
    let state = demo::state();
    assert!(state.effects.bass_enabled && state.effects.bass_intensity > 0.5);
    session.connect(state.clone());
    session.requests();
    session.load_measurement(&curve_file(&dir));
    session.reference_mut().select_target(TargetSel::Ultra);
    session.auto_eq();
    session.feed(AppEvent::Reference(
        fitted.recv_timeout(Duration::from_secs(120)).unwrap(),
    ));
    let fit = session.sent_chain();
    let peak = tone::peak_db(&fit.bands, &fit.effects, state.sample_rate, state.channels);
    assert!(
        fit.preamp_db + peak <= 0.011,
        "{} over",
        fit.preamp_db + peak
    );
}

#[test]
fn a_drag_back_to_where_it_began_leaves_nothing_behind() {
    let mut session = flat(0.0);
    session.model.begin_gesture();
    session.set_tone(ToneSlot::Voice, 6.0, EditPhase::Live);
    session.set_tone(ToneSlot::Voice, 0.0, EditPhase::Live);
    session.set_tone(ToneSlot::Voice, 0.0, EditPhase::Commit);
    session.model.end_gesture();
    assert!(preamp(&session).abs() < 1e-9 && !session.model.can_undo());
    assert_eq!(session.status_text(), None);
}

#[test]
fn a_preamp_with_room_to_spare_stays() {
    let mut session = flat(-12.0);
    session.set_tone(ToneSlot::Voice, 6.0, EditPhase::Commit);
    session.use_starting_point(StartingPoint::Warm);
    assert!((preamp(&session) + 12.0).abs() < 1e-9);
    assert_eq!(session.status_text(), None);
}

#[test]
fn a_starting_point_and_its_preamp_are_one_step() {
    let mut session = flat(0.0);
    session.use_starting_point(StartingPoint::BassBoost);
    let chain = session.sent_chain();
    assert!(chain.preamp_db < -5.0 && peak(&chain.bands) + chain.preamp_db < 0.02);
    assert!(session.status_text().unwrap().starts_with("Preamp lowered"));
    session.model.undo();
    assert!(preamp(&session).abs() < 1e-9 && !session.model.can_undo());
}

#[test]
fn a_kept_test_result_brings_its_preamp() {
    let mut session = flat(0.0);
    session.start_listening_test();
    assert_eq!(
        session.status_text(),
        Some("Preamp lowered during the test to avoid clipping")
    );
    session.stop_listening_test();
    session.requests();
    assert!(preamp(&session).abs() < 1e-9);

    finished_test(&mut session);
    session.apply_listening_test();
    let kept = session.sent_chain();
    assert!(kept.preamp_db < 0.0 && peak(&kept.bands) + kept.preamp_db < 0.02);
    let said = session.status_text().unwrap();
    assert!(said.contains("part of your sound. Preamp lowered to \u{2212}"));
    session.model.undo();
    assert!(session.sent_chain().preamp_db.abs() < 1e-9 && !session.model.can_undo());
}

#[test]
fn a_listening_test_plays_with_the_power_on_and_is_one_undo_step() {
    let mut session = Session::offline();
    session.connect(DaemonState {
        enabled: false,
        ..demo::state()
    });
    session.requests();
    let before = demo::state().bands;

    session.start_listening_test();
    assert_eq!(session.playing(), Some(Variant::A));
    let commands = session.commands();
    assert!(matches!(
        commands.as_slice(),
        [Command::ApplyState { enabled: true, .. }]
    ));
    assert!(!session.model.is_dirty() && !session.model.can_undo());

    session.set_tone(ToneSlot::Bass, 2.0, EditPhase::Commit);
    assert_eq!(session.status_text(), Some(TEST_RUNNING));
    session.play_variant(Variant::B);
    assert_eq!(session.playing(), Some(Variant::B));
    for _ in 0..ListeningTest::ROUNDS {
        session.answer(Choice::PreferA);
    }
    let test = session.listening_test().unwrap();
    assert_eq!(test.progress(), tone::TestProgress::Finished);
    let result = test.result();
    session.requests();

    session.apply_listening_test();
    assert!(session.listening_test().is_none());
    assert!(session.settle().contains(Changes::STATE));
    let kept = session.sent_chain();
    assert_eq!(ToneValues::read(&kept.bands), result);
    assert!(kept.preamp_db <= demo::state().preamp_db && peak(&kept.bands) + kept.preamp_db < 0.02);
    assert!(session.model.is_dirty());

    // Undo leads to the chain before the test, not to the last variant played.
    session.model.undo();
    let undone = session.sent_chain();
    assert!(undone.bands == before && !undone.enabled);
    assert!(!session.model.can_undo());

    // Stopping puts the power back too.
    session.connect(DaemonState {
        enabled: false,
        ..demo::state()
    });
    session.start_listening_test();
    session.commands();
    session.stop_listening_test();
    assert!(!session.sent_chain().enabled);
}

#[test]
fn a_stopped_listening_test_leaves_no_trace() {
    let mut session = connected();
    session.start_listening_test();
    session.answer(Choice::PreferB);
    session.requests();

    session.stop_listening_test();
    assert!(session.listening_test().is_none() && session.playing().is_none());
    let back = session.sent_chain();
    assert_eq!(back.bands, demo::state().bands);
    assert!((back.preamp_db - demo::state().preamp_db).abs() < 1e-9);
    assert!(!session.model.can_undo() && !session.model.is_dirty());
}

/// A finished test that raised the treble, its commands read.
fn finished_test(session: &mut Session) -> ToneValues {
    session.start_listening_test();
    let raised = |session: &Session| {
        let test = session.listening_test().unwrap();
        let Ok(chain) = chain_of(
            test.variant_state(Variant::A),
            session.model.shown().unwrap(),
        ) else {
            panic!("not a whole chain");
        };
        ToneValues::read(&chain.bands).get(ToneSlot::Air) > 0.0
    };
    session.answer(Choice::SoundTheSame);
    let choice = if raised(session) {
        Choice::PreferA
    } else {
        Choice::PreferB
    };
    session.answer(choice);
    while session.listening_test().unwrap().progress() != tone::TestProgress::Finished {
        session.answer(Choice::SoundTheSame);
    }
    session.requests();
    session.listening_test().unwrap().result()
}

#[test]
fn leaving_a_running_test_gives_the_sound_back_and_says_so() {
    let mut session = connected();
    session.start_listening_test();
    session.answer(Choice::PreferB);
    session.requests();
    session.leave_listening_test();
    assert!(session.listening_test().is_none());
    assert_eq!(session.sent_chain().bands, demo::state().bands);
    let said = session.status_text().unwrap();
    assert!(said.contains("sound from before is back"), "{said}");
}

#[test]
fn a_result_waits_while_the_user_is_elsewhere() {
    let mut session = connected();
    let result = finished_test(&mut session);
    session.leave_listening_test();
    assert_eq!(session.sent_chain().bands, demo::state().bands);
    let said = session.status_text().unwrap();
    assert!(said.contains("sound from before is back") && said.contains("result"));
    assert!(session.listening_test().is_some() && session.playing().is_none());
    // Once: leaving again says and sends nothing.
    session.model.say("something else");
    session.leave_listening_test();
    assert_eq!(session.status_text(), Some("something else"));

    // Meanwhile the chain is the user's again, and another profile is no reason to forget.
    session.daemon_loads("Rock");
    session.requests();
    session.set_tone(ToneSlot::Voice, 2.0, EditPhase::Commit);
    let edited = session.sent_chain();

    // Back: the result plays on top of what was edited.
    session.resume_listening_test();
    let playing = ToneValues::read(&session.sent_chain().bands);
    assert_eq!(session.playing(), Some(Variant::A));
    assert_eq!(
        session.status_text(),
        Some("Your listening test result plays again")
    );
    assert!((playing.get(ToneSlot::Voice) - 2.0).abs() < 1e-9);
    assert!((playing.get(ToneSlot::Air) - result.get(ToneSlot::Air)).abs() < 1e-9);
    session.apply_listening_test();
    assert_eq!(ToneValues::read(&session.sent_chain().bands), playing);
    session.model.undo();
    assert_eq!(session.sent_chain().bands, edited.bands);
}

#[test]
fn a_waiting_result_leaves_the_sound_alone() {
    let mut session = connected();
    finished_test(&mut session);
    session.leave_listening_test();
    session.requests();
    // Neither a reconnect nor the end of the program plays anything.
    session.feed(AppEvent::Daemon(DaemonEvent::Disconnected));
    session.connect(demo::state());
    assert!(session.commands().is_empty() && session.listening_test().is_some());
    // It does not switch the equalizer on either.
    session.connect(DaemonState {
        enabled: false,
        ..demo::state()
    });
    session.resume_listening_test();
    assert!(session.commands().is_empty() && session.playing().is_none());
    session.shutdown();
    assert!(session.commands().is_empty());
}

#[test]
fn a_lost_connection_does_not_cost_the_chain_before_a_test() {
    let lost = || AppEvent::Daemon(DaemonEvent::Reconnecting);
    let mut session = connected();
    session.start_listening_test();
    session.answer(Choice::PreferB);
    session.requests();

    // Nothing is given up while nothing can be sent.
    session.feed(lost());
    session.stop_listening_test();
    session.apply_listening_test();
    session.answer(Choice::PreferA);
    let round = session.listening_test().unwrap().progress();
    assert_eq!(round, tone::TestProgress::Round { round: 2, total: 8 });
    assert!(session.commands().is_empty());
    // The test goes on where it was.
    session.connect(demo::state());
    assert!(session.sent_chain().enabled && session.listening_test().is_some());

    session.feed(lost());
    session.feed(AppEvent::Daemon(DaemonEvent::Disconnected));
    assert!(session.listening_test().is_none());
    // The daemon comes back with the variant it saved last.
    session.connect(DaemonState {
        preamp_db: -11.0,
        ..demo::state()
    });
    let back = session.sent_chain();
    assert_eq!(back.bands, demo::state().bands);
    assert!((back.preamp_db - demo::state().preamp_db).abs() < 1e-9);
    assert!(!session.model.is_dirty());
}

#[test]
fn a_test_keeps_its_chain_to_itself_until_a_profile_is_loaded_elsewhere() {
    let mut session = connected();
    session.start_listening_test();
    session.requests();
    session.model.set_preamp(3.0);
    session.model.undo();
    assert_eq!(session.model.save_profile("New"), Action::Refused);
    assert_eq!(session.model.load_profile("Late Night"), Action::Refused);
    assert_eq!(session.status_text(), Some(TEST_RUNNING));
    assert!(session.requests().is_empty());

    session.daemon_loads("Rock");
    assert!(session.listening_test().is_none());
    assert!(session.requests().is_empty());
    assert_eq!(session.model.save_profile("New"), Action::Started);

    // Also when that happened during a longer loss.
    session.start_listening_test();
    session.requests();
    session.feed(AppEvent::Daemon(DaemonEvent::Reconnecting));
    session.feed(AppEvent::Daemon(DaemonEvent::Disconnected));
    session.daemon_loads("Bass Heavy");
    assert!(session.commands().is_empty());
}

#[test]
fn loading_the_same_profile_again_keeps_what_it_remembers() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = connected();
    session.choose(&dir, TargetSel::Ultra);
    assert_eq!(session.model.load_profile("Reference"), Action::Started);
    session.finish();
    assert!(!session.model.is_dirty());
    assert_eq!(session.shows(), (Some("Acme One"), ULTRA.into()));
}

#[test]
fn a_running_listening_test_ends_with_the_program() {
    let mut session = connected();
    session.start_listening_test();
    session.requests();
    session.shutdown();
    assert!(matches!(
        session.commands().as_slice(),
        [Command::ApplyState { .. }]
    ));
}

#[test]
fn a_flush_waits_for_the_threads_and_not_for_stopped_ones() {
    use std::task::{Context, Poll, Waker};
    let mut session = connected();
    session.start_listening_test();
    session.shutdown();
    let mut flush = std::pin::pin!(session.flush());
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(flush.as_mut().poll(&mut cx), Poll::Pending);
    assert!(matches!(
        session.requests().as_slice(),
        [
            ..,
            Request::Send(Command::ApplyState { .. }),
            Request::Flush(_)
        ]
    ));
    // The threads are gone.
    session.workers = None;
    assert_eq!(flush.as_mut().poll(&mut cx), Poll::Ready(()));
}

#[test]
fn save_requests_reach_the_daemon_with_a_cleaned_name() {
    let mut session = connected();
    let _started = session.model.save_profile(" a\\b ");
    assert!(matches!(
        session.requests().as_slice(),
        [Request::Run { op: Op::Save { name, .. }, .. }] if name.as_str() == "a_b"
    ));
    assert_eq!(daemon_name(" a\\b "), "a_b");
    assert_eq!(daemon_name("/home/me/preset.fac"), "_home_me_preset.fac");
    assert_eq!(daemon_name(".."), "..");
}
