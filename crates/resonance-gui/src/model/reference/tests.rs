use super::*;
use resonance_ipc::{EffectsState, Meters};
use resonance_reference::download::SourceMeta;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

const CHILD: &str = crate::testing::ISOLATED_ENV;

/// The target library, the state file and the download cache live in the user's directories. Run
/// the test in a child process that has its own.
fn isolated(name: &str, body: fn()) {
    if std::env::var_os(CHILD).is_some() {
        return body();
    }
    let module = module_path!().split_once("::").unwrap().1;
    let dir = std::env::temp_dir().join(format!("resonance-ref-{}-{name}", std::process::id()));
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
        .env(CHILD, "1")
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    std::fs::remove_dir_all(&dir).ok();
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}\n{errors}"
    );
}

struct Rig {
    model: ReferenceModel,
    events: Receiver<RefEvent>,
    commands: Receiver<DlCmd>,
}

fn rig() -> Rig {
    let (tx, events) = channel();
    let mut model = ReferenceModel::in_memory(move |e| tx.send(e).unwrap());
    let (dl_tx, commands) = channel();
    model.downloads = Some(dl_tx);
    Rig {
        model,
        events,
        commands,
    }
}

/// A rig that may change the target library. Only for [`isolated`] tests.
fn saving_rig() -> Rig {
    let mut rig = rig();
    rig.model.store = Store::File(ReferenceModel::default_path());
    rig
}

fn silent(path: PathBuf) -> (ReferenceModel, Option<StoreError>) {
    ReferenceModel::open(path, |_| {})
}

fn line(from: f64, to: f64) -> RefCurve {
    RefCurve::from_points(vec![(20.0, from), (20_000.0, to)])
}

fn measurement(name: &str, iem: bool) -> Fetched {
    Fetched {
        name: name.to_owned(),
        iem,
        left: RefCurve::from_points(demo_measurement()),
        right: Some(line(80.0, 90.0)),
    }
}

fn entry(display: &str) -> ModelEntry {
    ModelEntry {
        source: "Site".to_owned(),
        display: display.to_owned(),
        file: display.to_owned(),
        base_url: "https://example.invalid/".to_owned(),
        kind: "Headphones".to_owned(),
    }
}

fn catalogue(models: &[&str]) -> Catalog {
    Catalog {
        sources: vec![SourceMeta {
            id: "site".to_owned(),
            name: "Site".to_owned(),
            enabled: true,
            loaded: true,
        }],
        models: models.iter().map(|m| entry(m)).collect(),
        targets: Vec::new(),
    }
}

fn band(freq: f64, gain_db: f64) -> BandState {
    fitted_band(&resonance_autoeq::EqFilter {
        kind: BandKind::Peak,
        freq,
        gain_db,
        q: 1.0,
    })
}

fn daemon(bass: f64) -> DaemonState {
    DaemonState {
        enabled: false,
        preamp_db: 0.0,
        eq_enabled: true,
        bands: vec![band(50.0, 1.0)],
        effects: EffectsState {
            bass_intensity: bass,
            ..EffectsState::default()
        },
        current_preset: None,
        sample_rate: 48_000.0,
        capture_rate: 48_000.0,
        channels: 2,
        out_channels: 2,
        channel_layout: Vec::new(),
        routing: None,
        spectrum: Vec::new(),
        phase_mode_linear: false,
        eq_fir_latency_frames: 0,
        active_output: None,
        mapped_profile: None,
        available_sinks: Vec::new(),
        sink_descriptions: Vec::new(),
        preferred_output: None,
        meters: Meters::default(),
        apps: Vec::new(),
        sinks: Vec::new(),
        dither_bits: None,
        convolution: None,
        audition: None,
    }
}

fn busy(on: bool) -> RefEvent {
    RefEvent::Download(DlEvent::Busy(on))
}

impl Rig {
    fn download(&mut self, event: DlEvent) -> Option<RefUpdate> {
        self.model.handle(RefEvent::Download(event), None)
    }

    /// Play the worker running one command that ends with `event`.
    fn job(&mut self, event: DlEvent) -> [Option<RefUpdate>; 2] {
        self.model.handle(busy(true), None);
        let update = self.download(event);
        [update, self.model.handle(busy(false), None)]
    }

    fn fit_event(&self) -> RefEvent {
        self.events.recv_timeout(Duration::from_secs(120)).unwrap()
    }

    fn ready_to_fit() -> Self {
        let mut r = rig();
        r.model.install(measurement("HD 650", false));
        r.model
            .select_target(TargetSel::File(DEFAULT_OVER_EAR_TARGET.to_owned()));
        r
    }
}

fn near(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() < tol, "{a} is not within {tol} of {b}");
}

fn mean(points: &[CurvePoint]) -> f64 {
    points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64
}

fn eq<'a>(bands: &'a [BandState], channels: Channels<'a>) -> EqInput<'a> {
    EqInput {
        bands,
        sample_rate: 48_000.0,
        channels,
    }
}

#[test]
fn adjustment_scales_have_the_true_zero() {
    near(Adjustment::Tilt.zero_position(), 2.0 / 3.0, 1e-12);
    near(Adjustment::Bass.zero_position(), 0.4, 1e-12);
    near(Adjustment::Ear.zero_position(), 0.5, 1e-12);
    near(Adjustment::Treble.zero_position(), 0.5, 1e-12);
    assert_eq!(Adjustment::Tilt.format(-0.8), "\u{2212}0.80 dB/oct");
    assert_eq!(Adjustment::Bass.format(4.0), "+4.0 dB");
}

#[test]
fn demo_measurement_spans_the_audible_band() {
    let m = demo_measurement();
    assert_eq!(m.len(), 96);
    near(m[0].0, 20.0, 1e-9);
    near(m[95].0, 20_000.0, 1e-6);
    assert!(m.windows(2).all(|w| w[0].0 < w[1].0));
    assert_eq!(DemoView::from_env_value("raw"), DemoView::Raw);
    assert_eq!(DemoView::from_env_value("norm"), DemoView::Normalized);
}

#[test]
fn search_ranks_names() {
    let q = |query: &str, name: &str| SearchQuery::new(query).rank(name).map(|r| r.0);
    let name = "Sennheiser HD 650";
    assert_eq!(q("sennheiser hd-650", name), Some(MatchQuality::Exact));
    assert_eq!(q("HD650", name), Some(MatchQuality::WholeWords));
    assert_eq!(q("hd6", name), Some(MatchQuality::WordStart));
    assert_eq!(q("650 senn", name), Some(MatchQuality::Anywhere));
    assert_eq!(q("hd 800", name), None);
    assert_eq!(q(" - ", name), None);
}

#[test]
fn search_puts_the_plain_model_first() {
    isolated("search_puts_the_plain_model_first", || {
        let mut r = rig();
        assert!(r.model.search_models("hd650", 5).is_empty());
        r.model.catalogue = Some(catalogue(&[
            "Sennheiser HD 6500",
            "Sennheiser HD 650 (worn pads)",
            "Sennheiser HD 600",
            "Sennheiser HD 650",
        ]));
        let names: Vec<_> = r
            .model
            .search_models("hd650", 5)
            .iter()
            .map(|m| m.display.clone())
            .collect();
        assert_eq!(
            names,
            [
                "Sennheiser HD 650",
                "Sennheiser HD 650 (worn pads)",
                "Sennheiser HD 6500"
            ]
        );
        assert_eq!(r.model.search_models("hd650", 1).len(), 1);
        assert_eq!(r.model.browse_models(" HD 65").count(), 3);
    });
}

#[test]
fn state_survives_a_restart() {
    isolated("state_survives_a_restart", || {
        let path = ReferenceModel::default_path();
        assert!(path.ends_with("resonance/reference.json"));
        let (mut m, error) = silent(path.clone());
        assert!(error.is_none() && m.needs_import());
        m.save().unwrap();
        assert!(!path.exists(), "nothing to save yet");

        m.install(measurement("HD 650", true));
        m.keep_measurement_for("Studio");
        m.select_target(TargetSel::Ultra);
        m.set_adjustment(Adjustment::Bass, 99.0);
        m.set_adjustment(Adjustment::Ear, f64::NAN);
        m.cycle_channel();
        m.toggle(RefOption::Bounds);
        m.save().unwrap();
        assert!(!path.with_extension("json.tmp").exists());

        let (mut m, error) = silent(path);
        assert!(error.is_none() && !m.needs_import());
        assert_eq!(m.measurement_name(), Some("HD 650"));
        assert_eq!(m.target_label(), "PEQdB Ultra");
        near(m.adjustment(Adjustment::Bass), 18.0, 1e-12);
        near(m.adjustment(Adjustment::Ear), 0.0, 1e-12);
        assert!(m.channel() == Channel::Left && m.is_on(RefOption::Bounds) && m.is_stereo());
        m.clear_measurement();
        assert!(m.on_profile_loaded("Studio", None).is_empty());
        assert_eq!(m.measurement_name(), Some("HD 650"));
    });
}

#[test]
fn a_damaged_file_is_kept_aside() {
    isolated("a_damaged_file_is_kept_aside", || {
        let path = ReferenceModel::default_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ half").unwrap();
        let (mut m, error) = silent(path.clone());
        assert!(matches!(error, Some(StoreError::Damaged { .. })));
        assert!(!m.needs_import());
        m.toggle(RefOption::Enabled);
        m.save().unwrap();
        assert_eq!(
            std::fs::read_to_string(path.with_extension("json.broken")).unwrap(),
            "{ half"
        );
        assert!(silent(path).1.is_none());
    });
}

#[test]
fn an_unreadable_file_is_never_overwritten() {
    isolated("an_unreadable_file_is_never_overwritten", || {
        let path = ReferenceModel::default_path();
        // A directory in its place: reading fails with something other than "not found".
        std::fs::create_dir_all(&path).unwrap();
        let (mut m, error) = silent(path);
        assert!(matches!(error, Some(StoreError::Read { .. })));
        m.toggle(RefOption::Enabled);
        assert!(matches!(m.save(), Err(StoreError::Protected { .. })));
    });
}

#[test]
fn legacy_state_is_imported_with_its_profiles() {
    isolated("legacy_state_is_imported_with_its_profiles", || {
        // The first release that stored this had no `show_bounds` and no `profile_meas`.
        let old = r#"{"enabled":true,"show_measurement":false,"normalized":false,"channel":2,
            "iem":true,"smoothing_oct":0.0416,"meas_name":"Acme One",
            "meas_left":{"points":[[20.0,80.0],[20000.0,70.0]]},
            "meas_right":{"points":[[20.0,81.0],[20000.0,71.0]]},
            "target_kind":3,"target_name":"","adj":[-0.5,2.0,0.0,1.0]"#;
        let (mut m, _) = silent(ReferenceModel::default_path());
        m.import_legacy(&format!("{old}}}")).unwrap();
        assert!(m.channel() == Channel::Right && !m.is_on(RefOption::Bounds));

        let (mut m, _) = silent(ReferenceModel::default_path());
        let bundles = r#","show_bounds":true,"profile_meas":{"Night":{"name":"Acme Two","iem":false,
            "left":{"points":[[20.0,60.0],[20000.0,61.0]]},"right":null}}}"#;
        m.import_legacy(&format!("{old}{bundles}")).unwrap();
        assert!(!m.needs_import());
        assert_eq!(m.measurement_name(), Some("Acme One"));
        assert_eq!(m.target_label(), "PEQdB Ultra");
        near(m.adjustment(Adjustment::Tilt), -0.5, 1e-12);
        m.save().unwrap();

        let (mut m, _) = silent(ReferenceModel::default_path());
        assert!(m.on_profile_loaded("Night", None).is_empty());
        assert_eq!(m.measurement_name(), Some("Acme Two"));
        assert!(!m.is_stereo());

        assert!(matches!(m.import_legacy("[]"), Err(StoreError::Legacy(_))));
        assert_eq!(m.measurement_name(), Some("Acme Two"));
    });
}

#[test]
fn profiles_carry_their_measurement() {
    isolated("profiles_carry_their_measurement", || {
        let mut m = rig().model;
        m.install(measurement("A", false));
        m.keep_measurement_for("One");
        m.on_profile_duplicated("One", "One copy");
        m.install(measurement("B", false));
        m.on_profile_renamed("One", "Two");
        assert_eq!(m.measurement_name(), Some("B"));

        // A profile that only has a measurement from an older version shows it.
        assert!(m.on_profile_loaded("One copy", None).is_empty());
        assert_eq!(m.measurement_name(), Some("A"));
        m.install(measurement("B", false));
        assert!(m.on_profile_loaded("Two", None).is_empty());
        assert_eq!(m.measurement_name(), Some("A"));
        // One without anything keeps what is on screen.
        m.install(measurement("B", false));
        assert!(m.on_profile_loaded("One", None).is_empty());
        m.on_profile_deleted("Two");
        assert!(m.on_profile_loaded("Two", None).is_empty());
        assert_eq!(m.measurement_name(), Some("B"));

        // Keeping no measurement drops the one it had.
        m.clear_measurement();
        m.keep_measurement_for("One copy");
        m.install(measurement("C", false));
        assert!(m.on_profile_loaded("One copy", None).is_empty());
        assert_eq!(m.measurement_name(), Some("C"));
    });
}

#[test]
fn a_profile_shows_what_is_remembered_for_it() {
    isolated("a_profile_shows_what_is_remembered_for_it", || {
        let mut m = rig().model;
        m.install(measurement("A", false));
        m.select_target(TargetSel::Ultra);
        let chosen = m.selection();
        assert_eq!(chosen.names().measurement.as_deref(), Some("A"));
        assert_eq!(chosen.names().target.as_deref(), Some("PEQdB Ultra"));
        m.keep_measurement_for("One");

        // No measurement and no target are a choice like any other.
        m.clear_measurement();
        m.select_target(TargetSel::None);
        let nothing = m.selection().names();
        assert_eq!(nothing, ProfileReference::default());
        assert!(m.on_profile_loaded("One", Some(&chosen.names())).is_empty());
        assert!(m.selection() == chosen);
        assert!(m.on_profile_loaded("Two", Some(&nothing)).is_empty());
        assert_eq!(
            (m.measurement_name(), m.target_label().as_str()),
            (None, "None")
        );

        // What is gone is named, and its place on screen stays as it was.
        m.show(chosen.clone());
        let lost = ProfileReference {
            measurement: Some("Lost".into()),
            target: Some("Removed".into()),
        };
        assert_eq!(
            m.on_profile_loaded("Two", Some(&lost)),
            [
                "measurement \u{201c}Lost\u{201d}",
                "target \u{201c}Removed\u{201d}"
            ]
        );
        assert!(m.selection() == chosen);
        // A target that left the library is not selected again by the way back either.
        m.state.hidden.insert("PEQdB Ultra".into());
        m.select_target(TargetSel::None);
        m.show(chosen);
        assert_eq!(
            (m.measurement_name(), m.target_label().as_str()),
            (Some("A"), "None")
        );
    });
}

#[test]
fn customized_targets_are_saved_and_selected() {
    isolated("customized_targets_are_saved_and_selected", || {
        let mut m = saving_rig().model;
        assert!(matches!(m.save_customized("x"), Err(RefError::NoTarget)));
        assert!(m.customizer_preview(16).is_none());
        m.select_target(TargetSel::File("Diffuse Field".to_owned()));
        m.set_adjustment(Adjustment::Bass, 6.0);
        let preview = m.customizer_preview(64).unwrap();
        near(mean(&preview.base), 0.0, 0.2);
        near(preview.adjusted[0].1 - preview.base[0].1, 6.0, 0.3);

        assert_eq!(m.save_customized("  ").unwrap(), "Diffuse Field (custom)");
        assert_eq!(m.target_label(), "Diffuse Field (custom)");
        near(m.adjustment(Adjustment::Bass), 0.0, 1e-12);
        // The saved curve has the adjusted shape.
        let saved = m.customizer_preview(64).unwrap().base;
        let drop = |points: &[CurvePoint]| points[0].1 - points[63].1;
        near(drop(&saved), drop(&preview.adjusted), 0.05);
        assert_eq!(m.save_customized("a/b").unwrap(), "a_b");
        assert_eq!(
            m.save_customized("PEQdB Ultra").unwrap(),
            "PEQdB Ultra (added)"
        );
    });
}

#[test]
fn a_new_target_never_replaces_another() {
    isolated("a_new_target_never_replaces_another", || {
        let mut m = saving_rig().model;
        let mut save = |bass| {
            m.select_target(TargetSel::File("Diffuse Field".to_owned()));
            m.set_adjustment(Adjustment::Bass, bass);
            let name = m.save_customized("").unwrap();
            (name, m.state.base_curve().unwrap().interp(20.0))
        };
        let (first, low) = save(2.0);
        let (second, high) = save(8.0);
        assert_eq!(first, "Diffuse Field (custom)");
        assert_eq!(second, "Diffuse Field (custom) 2");
        near(high - low, 6.0, 0.3);
        m.select_target(TargetSel::File(first));
        near(m.state.base_curve().unwrap().interp(20.0), low, 0.01);

        // Files that are not listed count too, and so does the name after cleaning.
        let dir = resonance_ipc::paths::user_curve_dir();
        std::fs::write(dir.join("a_b.txt"), "notes").unwrap();
        assert_eq!(m.save_customized(" a/b ").unwrap(), "a_b 2");
        assert_eq!(
            std::fs::read_to_string(dir.join("a_b.txt")).unwrap(),
            "notes"
        );
        assert_eq!(
            m.save_customized("PEQdB Ultra").unwrap(),
            "PEQdB Ultra (added)"
        );
        assert_eq!(
            m.save_customized("PEQdB Ultra").unwrap(),
            "PEQdB Ultra (added) 2"
        );
    });
}

#[test]
fn a_demo_leaves_the_target_library_alone() {
    isolated("a_demo_leaves_the_target_library_alone", || {
        let mut owner = saving_rig().model;
        owner.select_target(TargetSel::DiamondBeta);
        let name = owner.save_customized("Mine").unwrap();
        owner.remove_target("PEQdB Ultra").unwrap();
        let count = owner.library().len();

        let mut demo = rig().model;
        demo.select_target(TargetSel::DiamondBeta);
        assert!(demo.remove_target(&name).is_err());
        assert!(demo.save_customized("Other").is_err());
        assert_eq!(demo.target_label(), "PEQdB Diamond β");
        demo.remove_target("PEQdB Diamond β").unwrap();
        assert_eq!(
            (demo.target_label().as_str(), demo.hidden_target_count()),
            ("None", 2)
        );
        assert_eq!(rig().model.hidden_target_count(), 1);
        demo.reset_library();
        assert_eq!(demo.hidden_target_count(), 0);
        assert_eq!(rig().model.library().len(), count);
    });
}

#[test]
fn only_files_of_a_sane_size_are_read() {
    isolated("only_files_of_a_sane_size_are_read", || {
        let mut m = saving_rig().model;
        let path = std::env::temp_dir().join(format!("resonance-big-{}.txt", std::process::id()));
        let mut body = "20,1\n1000,2\n20000,3\n".to_owned();
        body.push_str(&"# padding\n".repeat(1_700_000));
        std::fs::write(&path, body).unwrap();
        let results = [m.load_measurement(&path), m.import_target(&path).map(drop)];
        std::fs::remove_file(&path).unwrap();
        assert!(results.iter().all(Result::is_err), "{results:?}");
        assert!(m.load_measurement(&std::env::temp_dir()).is_err());
    });
}

#[test]
fn library_removes_and_resets() {
    isolated("library_removes_and_resets", || {
        let mut m = saving_rig().model;
        let count = m.library().len();
        m.select_target(TargetSel::Ultra);
        m.remove_target("PEQdB Ultra").unwrap();
        assert_eq!(m.target_label(), "None");
        assert_eq!((m.library().len(), m.hidden_target_count()), (count - 1, 1));

        let file = std::env::temp_dir().join(format!("resonance-ref-{}.csv", std::process::id()));
        std::fs::write(&file, b"frequency,raw \xb0\n20,1\n1000,2\n20000,3\n").unwrap();
        let name = m.import_target(&file).unwrap();
        m.load_measurement(&file).unwrap();
        std::fs::write(&file, "nothing here").unwrap();
        let refused = m.import_target(&file).unwrap_err();
        assert!(matches!(refused, RefError::NotACurve { .. }));
        let short = file.file_name().unwrap().to_str().unwrap();
        assert_eq!(refused.to_string(), format!("{short} is not a curve file"));
        std::fs::remove_file(&file).unwrap();
        assert!(matches!(
            m.load_measurement(&file),
            Err(RefError::ReadCurve { .. })
        ));
        assert_eq!(m.measurement_name(), Some(name.as_str()));
        assert_eq!(m.target_label(), name);
        assert!(m.is_on(RefOption::Enabled) && !m.is_stereo());

        m.reset_library();
        assert_eq!(m.library().len(), count + 1);
        m.remove_target(&name).unwrap();
        assert_eq!(m.library().len(), count);
    });
}

#[test]
fn capture_keeps_the_selection_and_uses_the_real_slope() {
    isolated(
        "capture_keeps_the_selection_and_uses_the_real_slope",
        || {
            let mut m = saving_rig().model;
            assert!(matches!(
                m.capture_result(&[], 48_000.0, ""),
                Err(RefError::NoMeasurement)
            ));
            assert!(matches!(
                m.measurement_to_target(),
                Err(RefError::NoMeasurement)
            ));
            m.install(Fetched {
                name: "Flat".to_owned(),
                iem: false,
                left: line(70.0, 70.0),
                right: None,
            });
            m.select_target(TargetSel::DiamondBeta);
            m.set_adjustment(Adjustment::Treble, 2.0);
            let steep = BandState {
                band_type: BandType::LowPass,
                slope_db_oct: 24,
                ..band(1000.0, 0.0)
            };
            assert_eq!(
                m.capture_result(&[steep], 48_000.0, " ").unwrap(),
                "Flat (EQ'd)"
            );
            assert_eq!(m.target_label(), "PEQdB Diamond β");
            near(m.adjustment(Adjustment::Treble), 2.0, 1e-12);
            m.select_target(TargetSel::File("Flat (EQ'd)".to_owned()));
            let saved = m.state.base_curve().unwrap();
            near(saved.interp(100.0) - saved.interp(2000.0), 24.2, 0.3);

            assert_eq!(m.measurement_to_target().unwrap(), "Flat");
            assert_eq!(m.target_label(), "Flat");
        },
    );
}

#[test]
fn overlay_compares_shapes_and_morphs() {
    isolated("overlay_compares_shapes_and_morphs", || {
        let mut m = rig().model;
        let bands = [band(1000.0, 6.0)];
        let input = eq(&bands, Channels::Combined);
        assert!(m.overlay(&input, ViewRange::FULL, 64).is_none());
        m.install(Fetched {
            name: "Flat".to_owned(),
            iem: false,
            left: line(70.0, 70.0),
            right: None,
        });
        m.toggle(RefOption::Bounds);
        let o = m.overlay(&input, ViewRange::FULL, 241).unwrap();
        assert!(o.target.is_none() && o.bounds.is_empty());
        near(mean(o.measured.as_ref().unwrap()), 0.0, 1e-9);
        assert_eq!(o.results[0].0, SeriesKey::Result);
        near(mean(&o.results[0].1), 0.0, 0.1);

        m.select_target(TargetSel::File(DEFAULT_OVER_EAR_TARGET.to_owned()));
        let absolute = m.overlay(&input, ViewRange::FULL, 241).unwrap();
        let target = absolute.target.clone().unwrap();
        assert_eq!(absolute.bounds.len(), 241);
        near(absolute.bounds[0].high_db - target[0].1, 6.2, 1e-9);
        assert!(absolute.peak_db() >= absolute.bounds[0].high_db.abs());

        m.toggle(RefOption::Normalize);
        assert!(m.is_morphing());
        assert!(m.advance_morph(Duration::from_millis(175)));
        near(m.morph(), 0.5, 1e-9);
        assert!(!m.advance_morph(Duration::from_secs(1)));
        assert!(!m.is_morphing());
        let normal = m.overlay(&input, ViewRange::FULL, 241).unwrap();
        assert!(normal.target.unwrap().iter().all(|p| p.1.abs() < 1e-9));
        near(normal.target_opacity, 0.0, 1e-9);
        near(
            normal.results[0].1[9].1,
            absolute.results[0].1[9].1 - target[9].1,
            1e-9,
        );

        // Clearing the measurement leaves the normalised view.
        m.clear_measurement();
        assert!(!m.is_on(RefOption::Normalize));
    });
}

#[test]
fn channel_results_and_legend() {
    isolated("channel_results_and_legend", || {
        let mut m = rig().model;
        let labels = ["FL".to_owned()];
        let channels = Channels::PerChannel {
            count: 2,
            labels: &labels,
        };
        let names =
            |m: &ReferenceModel, c| m.legend(c).into_iter().map(|e| e.label).collect::<Vec<_>>();
        assert!(names(&m, Channels::Combined).is_empty());
        assert_eq!(names(&m, channels), ["FL", "?"]);

        m.install(measurement("M", false));
        m.select_target(TargetSel::Ultra);
        m.toggle(RefOption::Bounds);
        assert_eq!(
            names(&m, Channels::Combined),
            ["Result", "Target", "Bounds", "Measured"]
        );
        m.toggle(RefOption::Normalize);
        m.toggle(RefOption::Raw);
        assert_eq!(names(&m, channels), ["Result FL", "Result ?", "Bounds"]);

        let left = BandState {
            channels: ChannelMask::single(0),
            ..band(1000.0, 9.0)
        };
        let o = m
            .overlay(&eq(&[left], channels), ViewRange::FULL, 65)
            .unwrap();
        assert!(o.measured.is_none());
        assert_eq!(o.results.len(), 2);
        assert!((o.results[0].1[36].1 - o.results[1].1[36].1).abs() > 5.0);

        m.toggle_series(SeriesKey::Target);
        assert!(m.is_series_hidden(SeriesKey::Target));
        m.toggle_series(SeriesKey::Target);
        assert!(!m.is_series_hidden(SeriesKey::Target));
    });
}

#[test]
fn auto_eq_keeps_the_effects_of_the_moment_it_lands() {
    isolated("auto_eq_keeps_the_effects_of_the_moment_it_lands", || {
        let mut r = Rig::ready_to_fit();
        assert!(r.model.can_auto_eq());
        r.model.auto_eq().unwrap();
        assert!(r.model.is_fitting() && !r.model.can_auto_eq());
        assert!(matches!(r.model.auto_eq(), Err(RefError::FitRunning)));
        let event = r.fit_event();
        let now = daemon(0.8);
        let Some(RefUpdate::Fitted {
            command,
            bands: count,
        }) = r.model.handle(event, Some(&now))
        else {
            panic!("no fit");
        };
        let Command::ApplyState {
            preamp_db,
            enabled,
            bands,
            effects,
        } = command
        else {
            panic!("wrong command");
        };
        assert!(enabled && preamp_db <= 0.0);
        assert_eq!(bands.len(), count);
        assert!((1..=AUTO_EQ_BANDS).contains(&count) && !bands.contains(&now.bands[0]));
        assert_eq!(effects, now.effects);
        assert!(!r.model.is_fitting());

        // The result is closer to the target than the plain measurement.
        let error = |bands: &[BandState]| {
            let mut m = Rig::ready_to_fit().model;
            m.toggle(RefOption::Normalize);
            m.advance_morph(MORPH);
            let o = m
                .overlay(&eq(bands, Channels::Combined), ViewRange::FULL, 200)
                .unwrap();
            o.results[0].1.iter().map(|p| p.1 * p.1).sum::<f64>()
        };
        assert!(error(&bands) < error(&[]) * 0.5);
    });
}

#[test]
fn stale_and_unusable_fits_are_dropped() {
    isolated("stale_and_unusable_fits_are_dropped", || {
        let mut r = Rig::ready_to_fit();
        let outcome = |id, bands| {
            RefEvent::Fitted(FitOutcome {
                id: FitId(id),
                preamp_db: 0.0,
                bands,
            })
        };
        let now = daemon(0.0);
        r.model.fit = Some((FitId(4), FitFor::AutoEq));
        assert!(
            r.model
                .handle(outcome(3, vec![band(1.0, 1.0)]), Some(&now))
                .is_none()
        );
        assert!(r.model.is_fitting());
        r.model.cycle_channel();
        assert!(!r.model.is_fitting());
        assert!(
            r.model
                .handle(outcome(4, vec![band(1.0, 1.0)]), Some(&now))
                .is_none()
        );

        r.model.fit = Some((FitId(5), FitFor::AutoEq));
        let update = r.model.handle(outcome(5, Vec::new()), Some(&now));
        assert!(matches!(update, Some(RefUpdate::NothingToCorrect)));
        r.model.fit = Some((FitId(6), FitFor::AutoEq));
        let update = r.model.handle(outcome(6, vec![band(1.0, 1.0)]), None);
        assert!(matches!(
            update,
            Some(RefUpdate::Failed(RefError::NotConnected))
        ));

        r.model.select_target(TargetSel::None);
        assert!(matches!(r.model.auto_eq(), Err(RefError::NoTarget)));
        r.model.clear_measurement();
        assert!(matches!(r.model.auto_eq(), Err(RefError::NoMeasurement)));
    });
}

#[test]
fn a_target_download_does_not_stop_a_fit() {
    isolated("a_target_download_does_not_stop_a_fit", || {
        let mut r = Rig::ready_to_fit();
        r.model.store = Store::File(ReferenceModel::default_path());
        r.model.fit = Some((FitId(4), FitFor::AutoEq));
        r.model.fetch_measurement_as_target(&entry("A")).unwrap();
        let [added, _] = r.job(DlEvent::FetchedTarget {
            name: "A".to_owned(),
            curve: line(1.0, 2.0),
        });
        assert!(matches!(added, Some(RefUpdate::TargetAdded { .. })));
        assert!(r.model.is_fitting());
        // A new selection asks a new question.
        r.model.select_target(TargetSel::File("A".to_owned()));
        assert!(!r.model.is_fitting());
    });
}

#[test]
fn only_the_latest_download_counts() {
    isolated("only_the_latest_download_counts", || {
        let mut r = rig();
        r.model.fetch_measurement(&entry("A")).unwrap();
        r.model.fetch_measurement(&entry("B")).unwrap();
        assert!(matches!(r.commands.try_recv(), Ok(DlCmd::Fetch(m)) if m.display == "A"));
        let [first, _] = r.job(DlEvent::Fetched(measurement("A", false)));
        assert!(first.is_none() && r.model.measurement_name().is_none());
        assert!(r.model.is_downloading());
        let [second, _] = r.job(DlEvent::Fetched(measurement("B", true)));
        assert!(matches!(second, Some(RefUpdate::MeasurementLoaded { name }) if name == "B"));
        assert!(r.model.is_on(RefOption::Enabled) && !r.model.is_downloading());

        r.model.fetch_measurement(&entry("C")).unwrap();
        r.model.clear_measurement();
        assert!(r.job(DlEvent::Fetched(measurement("C", false)))[0].is_none());
        assert!(r.model.measurement_name().is_none());
    });
}

#[test]
fn downloads_report_failures_and_added_targets() {
    isolated("downloads_report_failures_and_added_targets", || {
        let mut r = saving_rig();
        // The words are the downloader's own. Its site answered: the entry is what is wrong.
        r.model.fetch_measurement(&entry("A")).unwrap();
        let said = "fetch failed: Site has no file for this entry";
        let [_, end] = r.job(DlEvent::Status(said.to_owned()));
        let told = format!("{said}. Try another entry or source.");
        assert!(
            matches!(end, Some(RefUpdate::Failed(RefError::Download { detail })) if detail == told)
        );
        let status = r.model.download_status(Asker::Measurements).unwrap();
        assert_eq!(status.text, told);
        assert_eq!(status.outcome, DownloadOutcome::Failed);
        assert!(r.model.download_status(Asker::Targets).is_none());
        // No answer: another entry would fare no better, so that is not the advice.
        let connection = "Check the internet connection, or try again later.";
        r.model.fetch_measurement(&entry("A")).unwrap();
        let said = "fetch failed: could not reach Site";
        let [_, end] = r.job(DlEvent::Status(said.to_owned()));
        let told = format!("{said}. {connection}");
        assert!(
            matches!(end, Some(RefUpdate::Failed(RefError::Download { detail })) if detail == told)
        );
        let target = TargetEntry {
            source: "Site".to_owned(),
            name: "T".to_owned(),
            base_url: "https://example.invalid/".to_owned(),
        };
        for (said, advice) in [
            (
                "target fetch failed: no such file",
                "Try another entry or source.",
            ),
            (
                "target fetch failed: io: Network is unreachable",
                connection,
            ),
        ] {
            r.model.fetch_target(&target).unwrap();
            let [_, end] = r.job(DlEvent::Status(said.to_owned()));
            let told = format!("{said}. {advice}");
            assert!(
                matches!(end, Some(RefUpdate::Failed(RefError::Download { detail })) if detail == told)
            );
        }
        // Lists that did not come are a failure too, and no entry is to blame.
        r.model.forget_download_status();
        r.model.refresh_catalogue().unwrap();
        let [_, end] = r.job(DlEvent::Status("site list: io: down".to_owned()));
        assert!(matches!(end, Some(RefUpdate::Changed)));
        let status = r.model.download_status(Asker::Targets).unwrap();
        assert_eq!(status.text, "site list: io: down");
        assert_eq!(status.outcome, DownloadOutcome::Failed);
        // A refresh that says nothing has none.
        r.model.forget_download_status();
        r.model.refresh_catalogue().unwrap();
        r.job(DlEvent::Catalog(catalogue(&["A"])));
        assert!(r.model.download_status(Asker::Targets).is_none());

        r.model.fetch_measurement_as_target(&entry("A")).unwrap();
        let curve = line(1.0, 2.0);
        let [added, end] = r.job(DlEvent::FetchedTarget {
            name: "Diffuse Field".to_owned(),
            curve,
        });
        assert!(
            matches!(added, Some(RefUpdate::TargetAdded { name }) if name == "Diffuse Field (added)")
        );
        assert!(matches!(end, Some(RefUpdate::Changed)));
        assert_eq!(r.model.target_label(), "None");

        r.model.downloads = None;
        assert!(matches!(
            r.model.refresh_catalogue(),
            Err(RefError::DownloaderStopped)
        ));
        assert!(!r.model.is_downloading());
    });
}

#[test]
fn starting_the_downloader_asks_no_site_for_anything() {
    isolated("starting_the_downloader_asks_no_site_for_anything", || {
        // The real worker. A command to it is a job under way, and there is none.
        let mut started = ReferenceModel::in_memory(|_| {});
        started.start_downloader().unwrap();
        assert!(!started.is_downloading());
        // The first screen that needs the catalogue asks for it, once.
        let mut r = rig();
        assert!(r.commands.try_recv().is_err());
        r.model.ensure_catalogue().unwrap();
        assert!(matches!(r.commands.try_recv(), Ok(DlCmd::Init)));
        assert!(r.commands.try_recv().is_err() && r.model.is_downloading());
    });
}

#[test]
fn catalogue_is_requested_once_and_sources_toggle() {
    isolated("catalogue_is_requested_once_and_sources_toggle", || {
        let mut r = rig();
        r.model.ensure_catalogue().unwrap();
        r.model.ensure_catalogue().unwrap();
        assert!(matches!(r.commands.try_recv(), Ok(DlCmd::Init)));
        assert!(r.commands.try_recv().is_err());
        r.job(DlEvent::Catalog(catalogue(&["A"])));
        r.model.ensure_catalogue().unwrap();
        r.model.toggle_source("unknown").unwrap();
        r.model.toggle_source("site").unwrap();
        assert!(matches!(r.commands.try_recv(), Ok(DlCmd::SetEnabled(id, false)) if id == "site"));
        r.model.select_sources(SourceSelection::All).unwrap();
        assert!(matches!(r.commands.try_recv(), Ok(DlCmd::SetAll(true))));
    });
}

#[test]
fn tune_waits_for_the_catalogue_and_picks_the_target_by_type() {
    isolated(
        "tune_waits_for_the_catalogue_and_picks_the_target_by_type",
        || {
            let mut r = rig();
            r.model.tune_by_name("acme 1");
            assert!(
                matches!(r.model.tune_stage(), TuneStage::Searching { query } if query == "acme 1")
            );
            assert!(matches!(r.commands.try_recv(), Ok(DlCmd::Init)));
            r.model.handle(busy(true), None);
            r.download(DlEvent::Catalog(catalogue(&["Acme 10", "Acme 1"])));
            assert!(
                matches!(r.model.tune_stage(), TuneStage::Downloading { model } if model == "Acme 1")
            );
            r.model.handle(busy(false), None);
            assert!(matches!(r.commands.try_recv(), Ok(DlCmd::Fetch(m)) if m.display == "Acme 1"));

            r.job(DlEvent::Fetched(measurement("Acme 1", true)));
            assert!(matches!(r.model.tune_stage(), TuneStage::Fitting { .. }));
            assert_eq!(r.model.target_label(), DEFAULT_IN_EAR_TARGET);
            let event = r.fit_event();
            let update = r.model.handle(event, Some(&daemon(0.2)));
            assert!(matches!(update, Some(RefUpdate::Fitted { .. })));
            assert!(matches!(r.model.tune_stage(), TuneStage::Done { model } if model == "Acme 1"));

            // A chosen target is kept.
            r.model.select_target(TargetSel::Ultra);
            r.model.tune_with(&entry("Acme 10"));
            r.job(DlEvent::Fetched(measurement("Acme 10", false)));
            assert_eq!(r.model.target_label(), "PEQdB Ultra");
            r.model.cancel_tune();
            assert!(!r.model.is_fitting() && matches!(r.model.tune_stage(), TuneStage::Idle));
        },
    );
}

#[test]
fn tune_failures_are_told_apart() {
    isolated("tune_failures_are_told_apart", || {
        let mut r = rig();
        r.model.tune_by_name("acme");
        r.job(DlEvent::Catalog(Catalog::default()));
        assert!(matches!(
            r.model.tune_stage(),
            TuneStage::Failed(TuneError::CatalogueUnavailable { .. })
        ));

        r.model.catalogue = Some(catalogue(&["Acme"]));
        r.model.tune_by_name("other");
        assert!(
            matches!(r.model.tune_stage(), TuneStage::Failed(TuneError::NoMatch { query }) if query == "other")
        );

        r.model.tune_by_name("acme");
        r.job(DlEvent::Status("fetch failed: gone".to_owned()));
        assert!(
            matches!(r.model.tune_stage(), TuneStage::Failed(TuneError::Download { model, others: OtherEntries::NotListed, .. }) if model == "Acme")
        );

        // The same name from a second database is another entry to pick.
        let mut two = catalogue(&["Acme", "Acme"]);
        two.models[1].base_url = "https://other.invalid/".to_owned();
        r.model.catalogue = Some(two);
        r.model.tune_by_name("acme");
        r.job(DlEvent::Status("fetch failed: gone".to_owned()));
        assert!(matches!(
            r.model.tune_stage(),
            TuneStage::Failed(TuneError::Download {
                others: OtherEntries::Listed,
                ..
            })
        ));
        r.model.catalogue = Some(catalogue(&["Acme"]));

        r.model.tune_by_name("acme");
        r.job(DlEvent::Fetched(measurement("Acme", false)));
        let event = r.fit_event();
        r.model.handle(event, None);
        assert!(matches!(
            r.model.tune_stage(),
            TuneStage::Failed(TuneError::Reference(RefError::NotConnected))
        ));

        r.model.tune_by_name("acme");
        r.model.cancel_tune();
        assert!(r.job(DlEvent::Fetched(measurement("Late", false)))[0].is_none());
        assert_eq!(r.model.measurement_name(), Some("Acme"));

        r.model.downloads = None;
        r.model.tune_by_name("acme");
        assert!(matches!(
            r.model.tune_stage(),
            TuneStage::Failed(TuneError::Reference(RefError::DownloaderStopped))
        ));
    });
}

#[test]
fn trying_again_fetches_the_entry_that_was_picked() {
    isolated("trying_again_fetches_the_entry_that_was_picked", || {
        let mut r = rig();
        r.model.catalogue = Some(catalogue(&["Acme HD600", "Acme HD 600"]));
        let asked = |r: &Rig| match r.commands.try_recv() {
            Ok(DlCmd::Fetch(m)) => m.display,
            _ => panic!("no download"),
        };
        r.model.tune_with(&entry("Acme HD 600"));
        assert_eq!(asked(&r), "Acme HD 600");
        r.job(DlEvent::Status("fetch failed: gone".to_owned()));
        r.model.retry_tune("hd 600");
        assert_eq!(asked(&r), "Acme HD 600");
        r.model.cancel_tune();

        // Nothing was found the last time: the typed name is looked up again.
        r.model.tune_by_name("other");
        r.model.catalogue = Some(catalogue(&["Other"]));
        r.model.retry_tune("other");
        assert_eq!(asked(&r), "Other");
    });
}

#[test]
fn demo_states() {
    isolated("demo_states", || {
        let mut m = rig().model;
        m.apply_demo();
        assert_eq!(m.measurement_name(), Some("Sennheiser HD 660S"));
        assert_eq!(m.target_label(), "Diffuse Field");
        assert!(m.is_on(RefOption::Bounds));

        assert!(m.apply_demo_reference(DemoView::Raw).is_err());
        let dir = resonance_ipc::paths::user_curve_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.txt"), "20 1\n20000 2").unwrap();
        std::fs::write(dir.join("a.txt"), "20 1\n20000 2").unwrap();
        m.apply_demo_reference(DemoView::Normalized).unwrap();
        assert_eq!(m.measurement_name(), Some("a"));
        assert!(m.is_on(RefOption::Normalize));
    });
}

#[test]
fn the_real_worker_tunes_from_a_filled_cache() {
    isolated("the_real_worker_tunes_from_a_filled_cache", || {
        let cache = resonance_ipc::paths::curve_cache_dir();
        std::fs::create_dir_all(&cache).unwrap();
        let points = demo_measurement()
            .iter()
            .map(|(f, db)| format!("{f} {db}"))
            .collect::<Vec<_>>()
            .join("\n");
        // Everything the worker asks for is cached and fresh, so it never reaches the network.
        for (name, body) in [
            (
                "squigsites.json",
                r#"[{"username":"dhrme","name":"Site","urlType":"subdomain","dbs":[{"type":"Headphones","folder":"/"}]}]"#,
            ),
            (
                "pb_dhrme__.json",
                r#"[{"name":"Acme","phones":[{"name":"One","file":"Acme One"}]}]"#,
            ),
            (
                "dhrme_squig_link_config_js",
                r#"const targets = [{ files: ["Some"] }];"#,
            ),
            ("dhrme_squig_link_data_Acme_20One_20L_txt", &points),
            ("dhrme_squig_link_data_Acme_20One_20R_txt", &points),
        ] {
            std::fs::write(cache.join(name), body).unwrap();
        }
        let (tx, events) = channel();
        let mut m = ReferenceModel::in_memory(move |e| tx.send(e).unwrap());
        m.start_downloader().unwrap();
        // The search is the first to ask the worker for anything.
        assert!(!m.is_downloading());
        m.tune_by_name("acme one");
        let now = daemon(0.5);
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut fitted = false;
        while !matches!(
            m.tune_stage(),
            TuneStage::Done { .. } | TuneStage::Failed(_)
        ) {
            let left = deadline.saturating_duration_since(Instant::now());
            let update = m.handle(events.recv_timeout(left).unwrap(), Some(&now));
            fitted |= matches!(update, Some(RefUpdate::Fitted { .. }));
        }
        assert!(fitted, "{:?}", m.tune_stage());
        assert_eq!(m.measurement_name(), Some("Acme One"));
        assert_eq!(m.target_label(), DEFAULT_OVER_EAR_TARGET);
        assert_eq!(m.browse_targets("some").count(), 1);
    });
}
