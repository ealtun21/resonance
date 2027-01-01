//! Client-side preferences in `<config_dir>/gui.toml`, with a one-time import of
//! the previous GUI's settings store.

use super::reference::file_name;
use resonance_ipc::AbSlot;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum UiMode {
    #[default]
    Simple,
    Advanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Page {
    #[default]
    Equalize,
    Effects,
    Mixer,
    Presets,
    Setup,
}

/// Tab of the Simple equalize page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TuneTab {
    #[default]
    ForMe,
    ByEar,
}

/// The headphone "Tune for me" last tuned the EQ for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Tuned {
    pub(crate) model: String,
    /// Print of the bands that tune left, to tell whether it is still in place.
    pub(crate) print: i64,
}

/// What the graph compared a profile against while it was the current one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProfileReference {
    /// The name of the measurement. Without one, "no measurement" was the choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) measurement: Option<String>,
    /// The target as the list of targets names it, if one was selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct WindowSize {
    pub(crate) width: f32,
    pub(crate) height: f32,
}

/// How large the interface is drawn, in percent. Always within the limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "i64")]
pub(crate) struct Zoom(u16);

impl Zoom {
    pub(crate) const MIN: Self = Self(70);
    pub(crate) const MAX: Self = Self(200);
    const STEP: u16 = 10;

    pub(crate) const fn percent(self) -> u16 {
        self.0
    }

    /// The factor every length is multiplied by.
    pub(crate) fn scale(self) -> f32 {
        f32::from(self.0) / 100.0
    }

    #[must_use]
    pub(crate) fn stepped(self, step: ZoomStep) -> Self {
        match step {
            ZoomStep::In => Self((self.0 + Self::STEP).min(Self::MAX.0)),
            ZoomStep::Out => Self((self.0 - Self::STEP).max(Self::MIN.0)),
            ZoomStep::Reset => Self::default(),
        }
    }
}

impl Default for Zoom {
    fn default() -> Self {
        Self(100)
    }
}

impl From<i64> for Zoom {
    fn from(percent: i64) -> Self {
        let within = percent.clamp(Self::MIN.0.into(), Self::MAX.0.into());
        u16::try_from(within).map_or_else(|_| Self::default(), Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoomStep {
    In,
    Out,
    Reset,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Prefs {
    /// Theme label; the theme module maps unknown labels to its default.
    pub(crate) theme: String,
    pub(crate) zoom: Zoom,
    pub(crate) ui_mode: UiMode,
    pub(crate) show_slope: bool,
    pub(crate) show_scope: bool,
    pub(crate) show_dynamics: bool,
    pub(crate) show_dither: bool,
    pub(crate) show_ir: bool,
    pub(crate) per_channel_eq: bool,
    pub(crate) last_page: Page,
    pub(crate) tune_tab: TuneTab,
    pub(crate) tour_seen: bool,
    /// The A/B slot the edits belong to. The daemon keeps the stored sounds while the GUI
    /// is closed, so a new run must not store into the wrong one.
    pub(crate) edited_slot: AbSlot,
    pub(crate) maximized: bool,
    // a table must come last in TOML
    pub(crate) window_size: Option<WindowSize>,
    pub(crate) tuned: Option<Tuned>,
    /// By profile, under the name the daemon stores it with.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) profile_reference: BTreeMap<String, ProfileReference>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            // The look a fresh install starts with (`Theme::default`).
            theme: "Ember".to_owned(),
            zoom: Zoom::default(),
            ui_mode: UiMode::default(),
            show_slope: false,
            show_scope: false,
            show_dynamics: false,
            show_dither: false,
            show_ir: false,
            per_channel_eq: false,
            last_page: Page::default(),
            tune_tab: TuneTab::default(),
            tour_seen: false,
            edited_slot: AbSlot::A,
            maximized: false,
            window_size: None,
            tuned: None,
            profile_reference: BTreeMap::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PrefsError {
    #[error("reading {}", file_name(path))]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("parsing {}", file_name(path))]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("parsing the old settings in {}", file_name(path))]
    Legacy {
        path: PathBuf,
        #[source]
        source: Box<ron::error::SpannedError>,
    },
    #[error("encoding settings")]
    Encode(#[from] toml::ser::Error),
    #[error("writing {}", file_name(path))]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Result of the startup load. `prefs` is always usable.
#[derive(Debug, Default)]
pub(crate) struct Loaded {
    pub(crate) prefs: Prefs,
    /// Raw JSON of the old GUI's reference state, only on the run that imports it.
    pub(crate) legacy_reference: Option<String>,
    /// `gui.toml` does not exist yet and should be written.
    pub(crate) first_run: bool,
    /// `gui.toml` holds settings this run could not read: do not write over them.
    pub(crate) keep_file: bool,
    pub(crate) problem: Option<PrefsError>,
}

pub(crate) fn default_path() -> PathBuf {
    resonance_ipc::paths::config_dir().join("gui.toml")
}

/// Where eframe kept the previous GUI's settings.
pub(crate) fn legacy_path() -> PathBuf {
    #[cfg(windows)]
    if let Some(roaming) = std::env::var_os("APPDATA") {
        return PathBuf::from(roaming)
            .join("Resonance")
            .join("data")
            .join("app.ron");
    }
    // The curve library's parent is `<data_home>/resonance`.
    let mut path = resonance_ipc::paths::user_curve_dir();
    path.set_file_name("app.ron");
    path
}

pub(crate) fn load(path: &Path, legacy: &Path) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<toml::Table>(&text) {
            Ok(table) => Loaded {
                prefs: from_table(table),
                ..Loaded::default()
            },
            Err(source) => Loaded {
                keep_file: set_aside(path).is_err(),
                problem: Some(PrefsError::Parse {
                    path: path.to_owned(),
                    source,
                }),
                ..Loaded::default()
            },
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => import_legacy(legacy),
        Err(source) => Loaded {
            keep_file: true,
            problem: Some(PrefsError::Read {
                path: path.to_owned(),
                source,
            }),
            ..Loaded::default()
        },
    }
}

/// Keep a damaged file as `gui.toml.broken`, for repair by hand. A copy, so that a linked
/// file stays where it is.
fn set_aside(path: &Path) -> io::Result<()> {
    std::fs::copy(path, path.with_extension("toml.broken")).map(drop)
}

/// Field by field, so one bad value does not reset the others.
fn from_table(mut table: toml::Table) -> Prefs {
    fn take<T: DeserializeOwned>(table: &mut toml::Table, key: &str, default: T) -> T {
        table
            .remove(key)
            .and_then(|value| value.try_into().ok())
            .unwrap_or(default)
    }
    let t = &mut table;
    let d = Prefs::default();
    Prefs {
        theme: take(t, "theme", d.theme),
        zoom: take(t, "zoom", d.zoom),
        ui_mode: take(t, "ui_mode", d.ui_mode),
        show_slope: take(t, "show_slope", d.show_slope),
        show_scope: take(t, "show_scope", d.show_scope),
        show_dynamics: take(t, "show_dynamics", d.show_dynamics),
        show_dither: take(t, "show_dither", d.show_dither),
        show_ir: take(t, "show_ir", d.show_ir),
        per_channel_eq: take(t, "per_channel_eq", d.per_channel_eq),
        last_page: take(t, "last_page", d.last_page),
        tune_tab: take(t, "tune_tab", d.tune_tab),
        tour_seen: take(t, "tour_seen", d.tour_seen),
        edited_slot: take(t, "edited_slot", d.edited_slot),
        maximized: take(t, "maximized", d.maximized),
        window_size: take(t, "window_size", d.window_size).filter(|s: &WindowSize| {
            [s.width, s.height]
                .iter()
                .all(|v| v.is_finite() && *v > 0.0)
        }),
        tuned: take(t, "tuned", d.tuned),
        // Entry by entry, for the same reason.
        profile_reference: take(t, "profile_reference", toml::Table::new())
            .into_iter()
            .filter_map(|(profile, kept)| Some((profile, kept.try_into().ok()?)))
            .collect(),
    }
}

fn import_legacy(path: &Path) -> Loaded {
    let first_run = Loaded {
        first_run: true,
        ..Loaded::default()
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return first_run,
        Err(source) => {
            return Loaded {
                problem: Some(PrefsError::Read {
                    path: path.to_owned(),
                    source,
                }),
                ..first_run
            };
        }
    };
    let mut store: HashMap<String, String> = match ron::from_str(&text) {
        Ok(store) => store,
        Err(source) => {
            return Loaded {
                problem: Some(PrefsError::Legacy {
                    path: path.to_owned(),
                    source: Box::new(source),
                }),
                ..first_run
            };
        }
    };
    let on = |key: &str| store.get(key).is_some_and(|v| v == "true");
    let defaults = Prefs::default();
    let prefs = Prefs {
        ui_mode: match store.get("ui_mode").map(|m| m.to_ascii_lowercase()) {
            Some(mode) if mode == "simple" => UiMode::Simple,
            // The old GUI had no simple mode for most of its life: keep the full tool.
            _ => UiMode::Advanced,
        },
        show_slope: on("show_slope"),
        show_scope: on("show_scope"),
        show_dynamics: on("show_dynamics"),
        show_dither: on("show_dither"),
        show_ir: on("show_ir"),
        per_channel_eq: on("per_channel_eq"),
        theme: store.remove("theme").unwrap_or(defaults.theme),
        ..Prefs::default()
    };
    Loaded {
        prefs,
        legacy_reference: store.remove("reference"),
        ..first_run
    }
}

pub(crate) fn save(path: &Path, prefs: &Prefs) -> Result<(), PrefsError> {
    let text = toml::to_string_pretty(prefs)?;
    write_atomic(path, &text)
}

/// Write a sibling temp file, then rename it over `path`.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<(), PrefsError> {
    use std::io::Write as _;
    // Renaming onto a symlink would replace it, breaking configs linked from a dotfiles repo.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let write = || {
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = target.with_extension("toml.tmp");
        // On disk before the rename, or a power cut can leave the settings file full of zeros.
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &target)
    };
    write().map_err(|source| PrefsError::Write {
        path: path.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dirs(tempfile::TempDir);

    impl Dirs {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }
        fn prefs(&self) -> PathBuf {
            self.0.path().join("config").join("gui.toml")
        }
        fn legacy(&self) -> PathBuf {
            self.0.path().join("app.ron")
        }
        fn load(&self) -> Loaded {
            load(&self.prefs(), &self.legacy())
        }
        fn put(&self, text: &str) {
            write_atomic(&self.prefs(), text).unwrap();
        }
    }

    const LEGACY: &str = r#"{
    "window": "(inner_size_points:Some((x:900.0,y:700.0)))",
    "theme": "Nord",
    "ui_mode": "advanced",
    "per_channel_eq": "true",
    "show_slope": "true",
    "show_ir": "maybe",
    "reference": "{\"enabled\":true,\"meas_name\":\"Test \\\"A\\\"\"}",
}"#;

    #[test]
    fn round_trips_every_field_and_leaves_no_temp_file() {
        let dirs = Dirs::new();
        let prefs = Prefs {
            theme: "Matrix".into(),
            zoom: Zoom(130),
            ui_mode: UiMode::Advanced,
            show_slope: true,
            show_scope: true,
            show_dynamics: true,
            show_dither: true,
            show_ir: true,
            per_channel_eq: true,
            last_page: Page::Presets,
            tune_tab: TuneTab::ByEar,
            tour_seen: true,
            edited_slot: AbSlot::B,
            maximized: true,
            window_size: Some(WindowSize {
                width: 1240.0,
                height: 760.5,
            }),
            tuned: Some(Tuned {
                model: "Sennheiser HD 650".into(),
                print: -7,
            }),
            profile_reference: [
                ("Bare".to_owned(), ProfileReference::default()),
                (
                    "Night [1]".to_owned(),
                    ProfileReference {
                        measurement: Some("Acme \"One\"".into()),
                        target: Some("Harman OE 2018".into()),
                    },
                ),
            ]
            .into(),
        };
        save(&dirs.prefs(), &prefs).unwrap();
        let loaded = dirs.load();
        assert_eq!(loaded.prefs, prefs);
        assert!(!loaded.first_run && loaded.problem.is_none());
        let files = std::fs::read_dir(dirs.prefs().parent().unwrap()).unwrap();
        assert_eq!(files.count(), 1);
    }

    #[test]
    fn no_files_means_defaults() {
        let loaded = Dirs::new().load();
        assert_eq!(loaded.prefs, Prefs::default());
        assert!(loaded.first_run && loaded.problem.is_none());
    }

    #[test]
    fn a_file_without_a_theme_gets_the_default_and_a_named_theme_is_kept() {
        let dirs = Dirs::new();
        dirs.put("tour_seen = true\n");
        assert_eq!(dirs.load().prefs.theme, "Ember");
        // The default of earlier versions is not moved to the new one.
        dirs.put("theme = \"Nocturne\"\n");
        assert_eq!(dirs.load().prefs.theme, "Nocturne");
    }

    #[test]
    fn one_bad_value_keeps_the_rest() {
        let dirs = Dirs::new();
        dirs.put(
            "theme = \"Nord\"\nui_mode = \"expert\"\nshow_ir = 3\ntour_seen = true\nnew = 1\n\
             [window_size]\nwidth = -5.0\nheight = 10.0\n",
        );
        let prefs = dirs.load().prefs;
        let expected = Prefs {
            theme: "Nord".into(),
            tour_seen: true,
            ..Prefs::default()
        };
        assert_eq!(prefs, expected);

        dirs.put(
            "[profile_reference.Day]\ntarget = \"Flat\"\n[profile_reference.Night]\ntarget = 3\n",
        );
        let kept = dirs.load().prefs.profile_reference;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept["Day"].target.as_deref(), Some("Flat"));
    }

    #[test]
    fn a_wild_zoom_is_clamped_and_a_missing_one_is_100() {
        let dirs = Dirs::new();
        for (text, percent) in [
            ("", 100),
            ("zoom = 70", 70),
            ("zoom = 200", 200),
            ("zoom = 9000000000", 200),
            ("zoom = 0", 70),
            ("zoom = -40", 70),
            ("zoom = \"big\"", 100),
        ] {
            dirs.put(text);
            assert_eq!(dirs.load().prefs.zoom.percent(), percent, "{text}");
        }
    }

    #[test]
    fn a_broken_file_gives_defaults_and_does_not_reimport() {
        let dirs = Dirs::new();
        dirs.put("theme = [");
        std::fs::write(dirs.legacy(), LEGACY).unwrap();
        let loaded = dirs.load();
        assert_eq!(loaded.prefs, Prefs::default());
        assert!(matches!(loaded.problem, Some(PrefsError::Parse { .. })));
        assert!(loaded.legacy_reference.is_none());
        let broken = dirs.prefs().with_extension("toml.broken");
        assert_eq!(std::fs::read_to_string(broken).unwrap(), "theme = [");
        assert!(!loaded.keep_file);
    }

    #[test]
    fn a_file_that_cannot_be_read_or_kept_is_not_written_over() {
        let dirs = Dirs::new();
        std::fs::create_dir_all(dirs.prefs()).unwrap();
        let loaded = dirs.load();
        assert!(matches!(loaded.problem, Some(PrefsError::Read { .. })));
        assert!(loaded.keep_file);

        let dirs = Dirs::new();
        dirs.put("theme = [");
        std::fs::create_dir(dirs.prefs().with_extension("toml.broken")).unwrap();
        assert!(dirs.load().keep_file);
    }

    #[test]
    fn imports_the_old_store_once_and_leaves_it_alone() {
        let dirs = Dirs::new();
        std::fs::write(dirs.legacy(), LEGACY).unwrap();
        let loaded = dirs.load();
        assert_eq!(loaded.prefs.theme, "Nord");
        assert_eq!(loaded.prefs.ui_mode, UiMode::Advanced);
        assert!(loaded.prefs.per_channel_eq && loaded.prefs.show_slope);
        assert!(!loaded.prefs.show_ir && !loaded.prefs.show_scope);
        assert_eq!(
            loaded.legacy_reference.as_deref(),
            Some(r#"{"enabled":true,"meas_name":"Test \"A\""}"#)
        );
        save(&dirs.prefs(), &loaded.prefs).unwrap();
        assert!(dirs.load().legacy_reference.is_none());
        assert_eq!(std::fs::read_to_string(dirs.legacy()).unwrap(), LEGACY);
    }

    #[test]
    fn a_malformed_old_store_is_reported_not_fatal() {
        let dirs = Dirs::new();
        std::fs::write(dirs.legacy(), "{ nope").unwrap();
        let loaded = dirs.load();
        assert_eq!(loaded.prefs, Prefs::default());
        assert!(matches!(loaded.problem, Some(PrefsError::Legacy { .. })));
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_symlink_keeps_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.toml"), dir.path().join("gui.toml"));
        std::fs::write(&real, "").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        save(&link, &Prefs::default()).unwrap();
        assert!(link.is_symlink());
        assert!(!std::fs::read_to_string(&real).unwrap().is_empty());
    }
}
