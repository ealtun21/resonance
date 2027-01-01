//! Reference overlay, squig.link downloads, Auto-EQ and "Tune for me".
//!
//! [`ReferenceModel`] owns the state and starts the background jobs. Jobs report through the
//! callback given at construction; the UI thread passes each event to [`ReferenceModel::handle`].

use super::prefs::ProfileReference;
use crate::curve::{CurvePoint, Response, ViewRange, log_grid};
use resonance_autoeq::{BandKind, Smoothing};
use resonance_ipc::curve::RefCurve;
use resonance_ipc::{BandScope, BandState, BandType, ChannelMask, Command, DaemonState};
use resonance_reference::download::{
    self, Catalog, DlCmd, DlEvent, Fetched, ModelEntry, TargetEntry,
};
use resonance_reference::reference::{
    Channel, LibEntry, MeasurementBundle, PersistedReference, ReferenceState, TargetSel,
    preference_bounds,
};
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// Duration of the normalise morph.
const MORPH: Duration = Duration::from_millis(350);
const AUTO_EQ_BANDS: usize = 10;
const AUTO_EQ_STEPS: usize = 3000;
const CAPTURE_POINTS: usize = 240;
/// Far above any real measurement; it only stops a wrong pick from filling the memory.
const MAX_CURVE_BYTES: u64 = 8 * 1024 * 1024;
const DEFAULT_OVER_EAR_TARGET: &str = "Harman OE 2018";
const DEFAULT_IN_EAR_TARGET: &str = "Harman IE 2019";

// Shared because the download pump and every fit thread each keep a handle for as long as they run.
type Emit = Arc<dyn Fn(RefEvent) + Send + Sync>;

// ── Errors ─────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub(crate) enum StoreError {
    #[error("reading {}", file_name(path))]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is damaged", file_name(path))]
    Damaged {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("reading the reference state of the previous version")]
    Legacy(#[source] serde_json::Error),
    #[error("encoding the reference state")]
    Encode(#[source] serde_json::Error),
    #[error("writing {}", file_name(path))]
    Write { path: PathBuf, source: io::Error },
    #[error("{} could not be read, so it is not overwritten", file_name(path))]
    Protected { path: PathBuf },
}

/// The whole path is too long for a message.
pub(super) fn file_name(path: &Path) -> std::path::Display<'_> {
    Path::new(path.file_name().unwrap_or(path.as_os_str())).display()
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RefError {
    #[error("could not read {}", file_name(path))]
    ReadCurve { path: PathBuf, source: io::Error },
    #[error("{} is not a curve file", file_name(path))]
    NotACurve { path: PathBuf },
    #[error("{} is too large for a curve file", file_name(path))]
    CurveTooLarge { path: PathBuf },
    #[error("the demo saves nothing")]
    Demo,
    #[error("could not write the target \u{201c}{name}\u{201d}")]
    WriteTarget { name: String },
    #[error("could not delete the target \u{201c}{name}\u{201d}")]
    RemoveTarget { name: String },
    #[error("load a measurement first")]
    NoMeasurement,
    #[error("choose a target first")]
    NoTarget,
    #[error("the sound engine is not connected")]
    NotConnected,
    #[error("Auto-EQ is already running")]
    FitRunning,
    #[error("starting a background thread")]
    Spawn(#[source] io::Error),
    #[error("the downloader is not running")]
    DownloaderStopped,
    /// `detail` is the downloader's own message.
    #[error("download failed: {detail}")]
    Download { detail: String },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum TuneError {
    #[error("the headphone list could not be loaded")]
    CatalogueUnavailable { detail: String },
    #[error("no measurement found for \u{201c}{query}\u{201d}")]
    NoMatch { query: String },
    #[error("the measurement of {model} could not be downloaded")]
    Download {
        model: String,
        detail: String,
        others: OtherEntries,
    },
    #[error(transparent)]
    Reference(#[from] RefError),
}

/// Whether the list has a further entry under the name of the one that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OtherEntries {
    Listed,
    NotListed,
}

// ── Events and updates ─────────────────────────────────────────────────────

/// Sent by background jobs, for [`ReferenceModel::handle`].
pub(crate) enum RefEvent {
    Download(DlEvent),
    Fitted(FitOutcome),
}

impl fmt::Debug for RefEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Download(DlEvent::Catalog(_)) => "Download(Catalog)",
            Self::Download(DlEvent::Status(_)) => "Download(Status)",
            Self::Download(DlEvent::Busy(_)) => "Download(Busy)",
            Self::Download(DlEvent::Fetched(_)) => "Download(Fetched)",
            Self::Download(DlEvent::FetchedTarget { .. }) => "Download(FetchedTarget)",
            Self::Fitted(_) => "Fitted",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FitId(u64);

#[derive(Debug)]
pub(crate) struct FitOutcome {
    id: FitId,
    preamp_db: f64,
    bands: Vec<BandState>,
}

/// What an event changed, when the caller has to do more than redraw.
#[derive(Debug)]
pub(crate) enum RefUpdate {
    /// Catalogue, download status or tune stage changed: redraw.
    Changed,
    /// A new measurement is shown. Mark the loaded profile unsaved.
    MeasurementLoaded {
        name: String,
    },
    /// A curve was added to the target library.
    TargetAdded {
        name: String,
    },
    /// Send `command` as one undo step.
    Fitted {
        command: Command,
        bands: usize,
    },
    /// Auto-EQ found nothing worth a band.
    NothingToCorrect,
    Failed(RefError),
}

/// Progress of "Tune for me".
#[derive(Debug, Default)]
pub(crate) enum TuneStage {
    #[default]
    Idle,
    /// Waiting for the headphone list.
    Searching {
        query: String,
    },
    Downloading {
        model: String,
    },
    Fitting {
        model: String,
    },
    Done {
        model: String,
    },
    Failed(TuneError),
}

/// Who a running fit belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FitFor {
    AutoEq,
    Tune,
}

/// How the downloader's message ends when the site answered and the entry is of no use.
const ENTRY_FAULTS: [&str; 5] = [
    "has no file for this entry",
    "could not be read",
    "no such file",
    "unreadable file",
    "unparseable target file",
];

/// What to do about a failed download. The downloader names the fault only in words: whatever
/// is not about the entry means that its site was not reached.
fn way_out(detail: &str) -> &'static str {
    if ENTRY_FAULTS.iter().any(|fault| detail.ends_with(fault)) {
        "Try another entry or source."
    } else {
        "Check the internet connection, or try again later."
    }
}

/// One command sent to the download worker, which runs them in order and brackets each with
/// `Busy(true)` / `Busy(false)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    Catalogue,
    /// Source selection changes; they report through a new catalogue only.
    Sources,
    Measurement,
    TuneMeasurement,
    Target,
    /// Delivered, or no longer wanted.
    Settled,
}

impl Job {
    const fn concerns(self, asker: Asker) -> bool {
        match self {
            Self::Catalogue | Self::Sources => true,
            Self::Measurement | Self::TuneMeasurement => matches!(asker, Asker::Measurements),
            Self::Target => matches!(asker, Asker::Targets),
            Self::Settled => false,
        }
    }
}

/// The dialogs that download something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asker {
    Measurements,
    Targets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadOutcome {
    /// Under way, or done.
    Fine,
    Failed,
}

/// What the downloader said, and about which job.
#[derive(Debug)]
pub(crate) struct DownloadStatus {
    pub(crate) text: String,
    pub(crate) outcome: DownloadOutcome,
    job: Job,
}

// ── View options ───────────────────────────────────────────────────────────

/// The overlay's on/off options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefOption {
    Enabled,
    Raw,
    Bounds,
    Normalize,
}

/// The target customizer's sliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Adjustment {
    Tilt,
    Bass,
    Ear,
    Treble,
}

impl Adjustment {
    pub(crate) const ALL: [Self; 4] = [Self::Tilt, Self::Bass, Self::Ear, Self::Treble];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Tilt => "Tilt",
            Self::Bass => "Bass",
            Self::Ear => "Ear",
            Self::Treble => "Treble",
        }
    }

    /// `(lowest, highest)` value.
    pub(crate) const fn range(self) -> (f64, f64) {
        match self {
            Self::Tilt => (-2.0, 1.0),
            Self::Bass => (-12.0, 18.0),
            Self::Ear | Self::Treble => (-12.0, 12.0),
        }
    }

    /// Track position 0..1 of a value.
    pub(crate) fn position_of(self, value: f64) -> f64 {
        let (lo, hi) = self.range();
        ((value - lo) / (hi - lo)).clamp(0.0, 1.0)
    }

    /// Track position of 0 dB, where the fill starts.
    pub(crate) fn zero_position(self) -> f64 {
        self.position_of(0.0)
    }

    pub(crate) fn format(self, value: f64) -> String {
        let text = match self {
            Self::Tilt => format!("{value:+.2} dB/oct"),
            Self::Bass | Self::Ear | Self::Treble => format!("{value:+.1} dB"),
        };
        text.replace('-', "\u{2212}")
    }
}

/// The customizer preview: both curves around the base target's mean level.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CustomizerPreview {
    pub(crate) base: Vec<CurvePoint>,
    pub(crate) adjusted: Vec<CurvePoint>,
}

/// Whether the graph shows one response or one per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Channels<'a> {
    Combined,
    PerChannel { count: usize, labels: &'a [String] },
}

impl Channels<'_> {
    fn names(self) -> Vec<String> {
        match self {
            Self::Combined => Vec::new(),
            Self::PerChannel { count, labels } => (0..count)
                .map(|c| labels.get(c).map_or("?", String::as_str).to_owned())
                .collect(),
        }
    }
}

/// Identifies a drawn curve, for the legend and its show/hide toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SeriesKey {
    Result,
    ChannelResult(usize),
    Target,
    Bounds,
    Measured,
    /// A channel's EQ response, when no overlay is shown.
    Channel(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LegendEntry {
    pub(crate) key: SeriesKey,
    pub(crate) label: String,
}

/// The preference band at one frequency.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BoundsPoint {
    pub(crate) log_f: f64,
    pub(crate) low_db: f64,
    pub(crate) high_db: f64,
}

/// The EQ the overlay is computed for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EqInput<'a> {
    pub(crate) bands: &'a [BandState],
    pub(crate) sample_rate: f64,
    pub(crate) channels: Channels<'a>,
}

/// Curves ready to draw. All of them are returned whether or not the legend hides them, so hiding
/// one does not move the dB axis.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Overlay {
    pub(crate) target: Option<Vec<CurvePoint>>,
    /// The target fades out as the normalised view flattens it onto the 0 dB line.
    pub(crate) target_opacity: f64,
    pub(crate) bounds: Vec<BoundsPoint>,
    pub(crate) measured: Option<Vec<CurvePoint>>,
    /// Measurement plus EQ: [`SeriesKey::Result`], or one [`SeriesKey::ChannelResult`] each.
    pub(crate) results: Vec<(SeriesKey, Vec<CurvePoint>)>,
}

impl Overlay {
    /// Largest deviation, for the dB axis.
    pub(crate) fn peak_db(&self) -> f64 {
        let bounds = self
            .bounds
            .iter()
            .map(|b| b.low_db.abs().max(b.high_db.abs()));
        self.target
            .iter()
            .chain(&self.measured)
            .chain(self.results.iter().map(|(_, points)| points))
            .flatten()
            .map(|&(_, db)| db.abs())
            .chain(bounds)
            .fold(0.0, f64::max)
    }
}

/// Selection of squig.link sources to switch to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceSelection {
    All,
    None,
    Default,
}

// ── Model ──────────────────────────────────────────────────────────────────

#[derive(Debug)]
enum Store {
    /// Demo mode and tests: nothing is written.
    Memory,
    File(PathBuf),
    /// Unreadable at start; writing would destroy it.
    Protected(PathBuf),
}

/// What the graph compares against: the measurement and the target.
#[derive(Clone, PartialEq)]
pub(crate) struct Selection {
    measurement: Option<MeasurementBundle>,
    target: TargetSel,
}

impl Selection {
    /// The names it is remembered by.
    pub(crate) fn names(&self) -> ProfileReference {
        ProfileReference {
            measurement: self.measurement.as_ref().map(|m| m.name.clone()),
            target: (self.target != TargetSel::None)
                .then(|| ReferenceState::label_for(&self.target)),
        }
    }
}

pub(crate) struct ReferenceModel {
    state: ReferenceState,
    store: Store,
    needs_import: bool,
    unsaved: bool,
    hidden_series: HashSet<SeriesKey>,
    /// 0 = absolute view, 1 = normalised view.
    morph: f64,

    emit: Emit,
    downloads: Option<Sender<DlCmd>>,
    jobs: VecDeque<Job>,
    catalogue: Option<Catalog>,
    status: Option<DownloadStatus>,
    /// The last message of the job that is running.
    job_message: String,
    measurements_fetched: u64,

    fit: Option<(FitId, FitFor)>,
    fits_started: u64,
    tune: TuneStage,
    /// The entry of the last tune, to try again with.
    tune_entry: Option<ModelEntry>,
}

impl ReferenceModel {
    /// Where the state is kept: `<data dir>/resonance/reference.json`.
    pub(crate) fn default_path() -> PathBuf {
        resonance_ipc::paths::user_curve_dir().with_file_name("reference.json")
    }

    /// Load the state from `path`. The model is usable even when an error is returned with it.
    pub(crate) fn open(
        path: PathBuf,
        emit: impl Fn(RefEvent) + Send + Sync + 'static,
    ) -> (Self, Option<StoreError>) {
        let mut model = Self::in_memory(emit);
        let error = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<PersistedReference>(&bytes) {
                Ok(saved) => {
                    model.restore(saved);
                    model.store = Store::File(path);
                    None
                }
                Err(source) => {
                    model.store = match std::fs::rename(&path, path.with_extension("json.broken")) {
                        Ok(()) => Store::File(path.clone()),
                        Err(_) => Store::Protected(path.clone()),
                    };
                    Some(StoreError::Damaged { path, source })
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                model.needs_import = true;
                model.store = Store::File(path);
                None
            }
            Err(source) => {
                model.store = Store::Protected(path.clone());
                Some(StoreError::Read { path, source })
            }
        };
        (model, error)
    }

    /// A model that never touches the state file.
    pub(crate) fn in_memory(emit: impl Fn(RefEvent) + Send + Sync + 'static) -> Self {
        Self {
            state: ReferenceState::default(),
            store: Store::Memory,
            needs_import: false,
            unsaved: false,
            hidden_series: HashSet::new(),
            morph: 0.0,
            emit: Arc::new(emit),
            downloads: None,
            jobs: VecDeque::new(),
            catalogue: None,
            status: None,
            job_message: String::new(),
            measurements_fetched: 0,
            fit: None,
            fits_started: 0,
            tune: TuneStage::Idle,
            tune_entry: None,
        }
    }

    // ── Persistence ────────────────────────────────────────────────────────

    /// Whether no state file existed, so the old one should be imported.
    pub(crate) const fn needs_import(&self) -> bool {
        self.needs_import
    }

    /// Take over the JSON the previous GUI kept under the `reference` key of its `app.ron`.
    /// Replaces the current state, so call it only when [`needs_import`](Self::needs_import).
    pub(crate) fn import_legacy(&mut self, json: &str) -> Result<(), StoreError> {
        let saved = serde_json::from_str(json).map_err(StoreError::Legacy)?;
        self.restore(saved);
        self.needs_import = false;
        self.unsaved = true;
        Ok(())
    }

    fn restore(&mut self, saved: PersistedReference) {
        self.state.restore(saved);
        self.morph = self.morph_target();
    }

    /// Write the state if it changed. Call it from a timer and on exit.
    pub(crate) fn save(&mut self) -> Result<(), StoreError> {
        if !self.unsaved {
            return Ok(());
        }
        match &self.store {
            Store::Memory => {}
            Store::Protected(path) => {
                return Err(StoreError::Protected { path: path.clone() });
            }
            Store::File(path) => {
                let json =
                    serde_json::to_vec(&self.state.to_persisted()).map_err(StoreError::Encode)?;
                write_atomically(path, &json).map_err(|source| StoreError::Write {
                    path: path.clone(),
                    source,
                })?;
            }
        }
        self.unsaved = false;
        Ok(())
    }

    // ── Options ────────────────────────────────────────────────────────────

    pub(crate) const fn is_on(&self, option: RefOption) -> bool {
        match option {
            RefOption::Enabled => self.state.enabled,
            RefOption::Raw => self.state.show_measurement,
            RefOption::Bounds => self.state.show_bounds,
            RefOption::Normalize => self.state.normalized,
        }
    }

    pub(crate) const fn toggle(&mut self, option: RefOption) {
        let value = match option {
            RefOption::Enabled => &mut self.state.enabled,
            RefOption::Raw => &mut self.state.show_measurement,
            RefOption::Bounds => &mut self.state.show_bounds,
            RefOption::Normalize => &mut self.state.normalized,
        };
        *value = !*value;
        self.unsaved = true;
    }

    // ── Target ─────────────────────────────────────────────────────────────

    /// Selectable targets, "None" first.
    pub(crate) fn target_options(&self) -> Vec<(String, TargetSel)> {
        self.state.target_options()
    }

    pub(crate) const fn selected_target(&self) -> &TargetSel {
        &self.state.target_sel
    }

    pub(crate) fn target_label(&self) -> String {
        self.state.target_label()
    }

    pub(crate) fn select_target(&mut self, target: TargetSel) {
        self.state.set_target(target);
        self.fit_inputs_changed();
    }

    pub(crate) const fn adjustment(&self, adjustment: Adjustment) -> f64 {
        match adjustment {
            Adjustment::Tilt => self.state.adj_tilt,
            Adjustment::Bass => self.state.adj_bass,
            Adjustment::Ear => self.state.adj_ear,
            Adjustment::Treble => self.state.adj_treble,
        }
    }

    const fn adjustment_mut(&mut self, adjustment: Adjustment) -> &mut f64 {
        match adjustment {
            Adjustment::Tilt => &mut self.state.adj_tilt,
            Adjustment::Bass => &mut self.state.adj_bass,
            Adjustment::Ear => &mut self.state.adj_ear,
            Adjustment::Treble => &mut self.state.adj_treble,
        }
    }

    pub(crate) fn set_adjustment(&mut self, adjustment: Adjustment, value: f64) {
        if !value.is_finite() {
            return;
        }
        let (lo, hi) = adjustment.range();
        *self.adjustment_mut(adjustment) = value.clamp(lo, hi);
        self.state.rebuild_target();
        self.fit_inputs_changed();
    }

    pub(crate) fn reset_adjustments(&mut self) {
        for adjustment in Adjustment::ALL {
            *self.adjustment_mut(adjustment) = 0.0;
        }
        self.state.rebuild_target();
        self.fit_inputs_changed();
    }

    /// `None` when no target is selected.
    pub(crate) fn customizer_preview(&self, n: usize) -> Option<CustomizerPreview> {
        let base = self.state.base_curve()?;
        let adjusted = self.state.target.as_ref()?;
        let offset = mean_offset(&base);
        let points = |curve: &RefCurve| {
            log_grid(ViewRange::FULL, n)
                .map(|log_f| (log_f, curve.interp(10f64.powf(log_f)) + offset))
                .collect()
        };
        Some(CustomizerPreview {
            base: points(&base),
            adjusted: points(adjusted),
        })
    }

    /// Bake the adjustments into a new library target and select it. A blank name becomes
    /// "<target> (custom)". Returns the name used.
    pub(crate) fn save_customized(&mut self, name: &str) -> Result<String, RefError> {
        let curve = self.state.target.clone().ok_or(RefError::NoTarget)?;
        let name = match name.trim() {
            "" => format!("{} (custom)", self.state.target_label()),
            name => name.to_owned(),
        };
        self.add_and_select_target(&name, &curve)
    }

    /// Import a curve file into the library, select it and show the overlay.
    pub(crate) fn import_target(&mut self, path: &Path) -> Result<String, RefError> {
        let curve = read_curve(path)?;
        let name = self.add_and_select_target(&file_stem(path, "target"), &curve)?;
        self.state.enabled = true;
        Ok(name)
    }

    /// Delete a user target, or hide a built-in one until the library is reset.
    pub(crate) fn remove_target(&mut self, label: &str) -> Result<(), RefError> {
        match self.store {
            Store::File(_) | Store::Protected(_) => self.state.remove_target_label(label),
            Store::Memory => self.hide_in_demo(label)?,
        }
        self.fit_inputs_changed();
        if self.library().iter().any(|entry| entry.label == label) {
            return Err(RefError::RemoveTarget {
                name: label.to_owned(),
            });
        }
        Ok(())
    }

    /// The visible library, for "Your targets".
    pub(crate) fn library(&self) -> Vec<LibEntry> {
        self.state.library_entries()
    }

    pub(crate) fn hidden_target_count(&self) -> usize {
        self.state.hidden_count()
    }

    /// Show every built-in target again. User targets are kept.
    pub(crate) fn reset_library(&mut self) {
        match self.store {
            Store::File(_) | Store::Protected(_) => self.state.reset_targets_to_defaults(),
            Store::Memory => self.state.hidden.clear(),
        }
    }

    /// A demo shows the user's real library: it hides a built-in target in memory only, and
    /// never deletes a file.
    fn hide_in_demo(&mut self, label: &str) -> Result<(), RefError> {
        if self
            .library()
            .iter()
            .any(|e| e.label == label && !e.builtin)
        {
            return Err(RefError::Demo);
        }
        self.state.hidden.insert(label.to_owned());
        if self.target_label() == label {
            self.state.set_target(TargetSel::None);
        }
        Ok(())
    }

    /// A running fit goes on: the new target has its own name, so the selected curve stays.
    fn add_target(&mut self, name: &str, curve: &RefCurve) -> Result<String, RefError> {
        if matches!(self.store, Store::Memory) {
            return Err(RefError::Demo);
        }
        let name = self.free_target_name(name);
        self.unsaved = true;
        self.state
            .write_target(&name, curve)
            .ok_or(RefError::WriteTarget { name })
    }

    /// `name` as the library will store it, numbered when a target or a file already has it.
    fn free_target_name(&self, name: &str) -> String {
        let mut name = match name.replace(['/', '\\'], "_").trim() {
            "" => "Custom Target".to_owned(),
            name => name.to_owned(),
        };
        let generated = [TargetSel::DiamondBeta, TargetSel::Ultra];
        if generated
            .iter()
            .any(|t| ReferenceState::label_for(t) == name)
            || self
                .state
                .targets
                .iter()
                .any(|t| t.builtin && t.name == name)
        {
            name.push_str(" (added)");
        }
        let dir = resonance_ipc::paths::user_curve_dir();
        let taken = |name: &str| {
            self.state.targets.iter().any(|t| t.name == name)
                || dir.join(format!("{name}.txt")).exists()
        };
        let mut free = name.clone();
        let mut number = 2;
        while taken(&free) {
            free = format!("{name} {number}");
            number += 1;
        }
        free
    }

    fn add_and_select_target(&mut self, name: &str, curve: &RefCurve) -> Result<String, RefError> {
        let name = self.add_target(name, curve)?;
        self.reset_adjustments();
        self.select_target(TargetSel::File(name.clone()));
        Ok(name)
    }

    // ── Measurement ────────────────────────────────────────────────────────

    /// Whether a measurement is stored with this profile.
    pub(crate) fn has_profile_measurement(&self, profile: &str) -> bool {
        self.state.has_profile_measurement(profile)
    }

    pub(crate) fn measurement_name(&self) -> Option<&str> {
        self.state
            .measurement
            .is_some()
            .then_some(self.state.measurement_name.as_str())
    }

    pub(crate) const fn is_stereo(&self) -> bool {
        matches!(&self.state.measurement_lr, Some((_, Some(_))))
    }

    pub(crate) const fn channel(&self) -> Channel {
        self.state.channel
    }

    /// L+R, then left, then right.
    pub(crate) fn cycle_channel(&mut self) {
        self.state.channel = match self.state.channel {
            Channel::Avg => Channel::Left,
            Channel::Left => Channel::Right,
            Channel::Right => Channel::Avg,
        };
        self.state.rebuild_measurement();
        self.fit_inputs_changed();
    }

    /// Load a local curve file as the measurement (treated as over-ear).
    pub(crate) fn load_measurement(&mut self, path: &Path) -> Result<(), RefError> {
        let left = read_curve(path)?;
        self.abandon_fetches();
        self.install(Fetched {
            name: file_stem(path, "measurement"),
            iem: false,
            left,
            right: None,
        });
        Ok(())
    }

    pub(crate) fn clear_measurement(&mut self) {
        self.abandon_fetches();
        self.state.clear_measurement();
        self.fit_inputs_changed();
    }

    fn install(&mut self, m: Fetched) {
        self.state.enabled = true;
        self.state.set_measurement(m.name, m.iem, m.left, m.right);
        self.fit_inputs_changed();
    }

    /// Add the measurement as shown (without EQ) to the library and select it.
    pub(crate) fn measurement_to_target(&mut self) -> Result<String, RefError> {
        let curve = self
            .state
            .measurement
            .clone()
            .ok_or(RefError::NoMeasurement)?;
        let name = self.state.measurement_name.clone();
        self.add_and_select_target(&name, &curve)
    }

    /// Suggested name for [`capture_result`](Self::capture_result).
    pub(crate) fn capture_name(&self) -> String {
        self.state.eqd_target_default_name()
    }

    /// Add measurement plus EQ to the library. The selected target and the adjustments stay as
    /// they are, unlike the other two save actions.
    pub(crate) fn capture_result(
        &mut self,
        bands: &[BandState],
        sample_rate: f64,
        name: &str,
    ) -> Result<String, RefError> {
        let measurement = self
            .state
            .measurement
            .as_ref()
            .ok_or(RefError::NoMeasurement)?;
        let response = Response::of(bands, sample_rate);
        let points: Vec<_> = log_grid(ViewRange::FULL, CAPTURE_POINTS)
            .map(|log_f| {
                let hz = 10f64.powf(log_f);
                (hz, measurement.interp(hz) + response.db_at(hz))
            })
            .collect();
        let mean = points.iter().map(|p| p.1).sum::<f64>() / points.len() as f64;
        let curve =
            RefCurve::from_points(points.into_iter().map(|(hz, db)| (hz, db - mean)).collect());
        let name = match name.trim() {
            "" => self.capture_name(),
            name => name.to_owned(),
        };
        self.add_target(&name, &curve)
    }

    // ── Overlay ────────────────────────────────────────────────────────────

    const fn morph_target(&self) -> f64 {
        if self.state.norm_view() { 1.0 } else { 0.0 }
    }

    /// Move the normalise morph along. Returns whether it needs another frame.
    pub(crate) fn advance_morph(&mut self, dt: Duration) -> bool {
        let target = self.morph_target();
        let step = dt.as_secs_f64() / MORPH.as_secs_f64();
        self.morph += (target - self.morph).clamp(-step, step);
        (self.morph - target).abs() > 1e-9
    }

    /// Progress of the normalised view: 0 = absolute, 1 = deviation from the target.
    pub(crate) const fn morph(&self) -> f64 {
        self.morph
    }

    /// Whether [`Self::advance_morph`] still has a way to go.
    pub(crate) fn is_morphing(&self) -> bool {
        (self.morph - self.morph_target()).abs() > 1e-9
    }

    /// The overlay curves at `n` points over `view`; `None` unless it is on and has a measurement.
    /// Every curve has its mean removed, so shapes are compared and loudness is not.
    pub(crate) fn overlay(&self, eq: &EqInput<'_>, view: ViewRange, n: usize) -> Option<Overlay> {
        let measurement = self
            .state
            .measurement
            .as_ref()
            .filter(|_| self.state.enabled)?;
        let shape = |curve: &RefCurve| -> Vec<CurvePoint> {
            let offset = mean_offset(curve);
            log_grid(view, n)
                .map(|log_f| (log_f, curve.interp(10f64.powf(log_f)) + offset))
                .collect()
        };
        let target = self.state.target.as_ref().map(shape);
        // What the normalised view subtracts from every curve.
        let baseline: Vec<f64> = match &target {
            Some(points) => points.iter().map(|&(_, db)| self.morph * db).collect(),
            None => vec![0.0; n.max(2)],
        };
        let measured: Vec<CurvePoint> = shape(measurement)
            .into_iter()
            .zip(&baseline)
            .map(|((log_f, db), base)| (log_f, db - base))
            .collect();
        let result = |response: &Response| -> Vec<CurvePoint> {
            let mean = response.mean_db();
            measured
                .iter()
                .zip(response.trace(view, n))
                .map(|(&(log_f, db), (_, eq_db))| (log_f, db + eq_db - mean))
                .collect()
        };
        let results = match eq.channels {
            Channels::Combined => vec![(
                SeriesKey::Result,
                result(&Response::of(eq.bands, eq.sample_rate)),
            )],
            Channels::PerChannel { count, .. } => (0..count)
                .map(|c| {
                    let response = Response::of_channel(eq.bands, c, eq.sample_rate);
                    (SeriesKey::ChannelResult(c), result(&response))
                })
                .collect(),
        };
        let target = target.map(|points| -> Vec<CurvePoint> {
            points
                .into_iter()
                .zip(&baseline)
                .map(|((log_f, db), base)| (log_f, db - base))
                .collect()
        });
        let bounds = target
            .iter()
            .filter(|_| self.state.show_bounds)
            .flatten()
            .map(|&(log_f, db)| {
                let (below, above) = preference_bounds(10f64.powf(log_f));
                BoundsPoint {
                    log_f,
                    low_db: db - below,
                    high_db: db + above,
                }
            })
            .collect();
        Some(Overlay {
            target,
            target_opacity: ((1.0 - self.morph) / 0.25).clamp(0.0, 1.0),
            bounds,
            measured: self.state.show_measurement.then_some(measured),
            results,
        })
    }

    /// Legend rows from top to bottom; empty for a plain single curve.
    pub(crate) fn legend(&self, channels: Channels<'_>) -> Vec<LegendEntry> {
        let row = |key, label: &str| LegendEntry {
            key,
            label: label.to_owned(),
        };
        let names = channels.names();
        if !self.state.active() {
            return names
                .iter()
                .enumerate()
                .map(|(c, name)| row(SeriesKey::Channel(c), name))
                .collect();
        }
        let has_target = self.state.target.is_some();
        let mut rows = match channels {
            Channels::Combined => vec![row(SeriesKey::Result, "Result")],
            Channels::PerChannel { .. } => names
                .iter()
                .enumerate()
                .map(|(c, name)| row(SeriesKey::ChannelResult(c), &format!("Result {name}")))
                .collect(),
        };
        if has_target && !self.state.normalized {
            rows.push(row(SeriesKey::Target, "Target"));
        }
        if has_target && self.state.show_bounds {
            rows.push(row(SeriesKey::Bounds, "Bounds"));
        }
        if self.state.show_measurement {
            rows.push(row(SeriesKey::Measured, "Measured"));
        }
        rows
    }

    pub(crate) fn is_series_hidden(&self, key: SeriesKey) -> bool {
        self.hidden_series.contains(&key)
    }

    pub(crate) fn toggle_series(&mut self, key: SeriesKey) {
        if !self.hidden_series.remove(&key) {
            self.hidden_series.insert(key);
        }
    }

    // ── Downloads ──────────────────────────────────────────────────────────

    /// Start the download worker. It asks no site for anything until a screen that shows
    /// measurements wants the catalogue ([`Self::ensure_catalogue`]) or a curve.
    pub(crate) fn start_downloader(&mut self) -> Result<(), RefError> {
        let (commands, events) = download::spawn(Arc::new(|| {}));
        let emit = Arc::clone(&self.emit);
        std::thread::Builder::new()
            .name("resonance-curve-events".into())
            .spawn(move || {
                for event in events {
                    emit(RefEvent::Download(event));
                }
            })
            .map_err(RefError::Spawn)?;
        self.downloads = Some(commands);
        Ok(())
    }

    fn send(&mut self, command: DlCmd, job: Job) -> Result<(), RefError> {
        self.downloads
            .as_ref()
            .and_then(|tx| tx.send(command).ok())
            .ok_or(RefError::DownloaderStopped)?;
        self.jobs.push_back(job);
        Ok(())
    }

    /// `None` until the first catalogue arrived.
    pub(crate) const fn catalogue(&self) -> Option<&Catalog> {
        self.catalogue.as_ref()
    }

    pub(crate) fn is_downloading(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// Whether a measurement asked for with [`fetch_measurement`](Self::fetch_measurement)
    /// is still on its way.
    pub(crate) fn is_fetching_measurement(&self) -> bool {
        self.jobs.contains(&Job::Measurement)
    }

    /// How many downloaded measurements were shown so far: a dialog that waits for one
    /// sees it arrive when this grows.
    pub(crate) const fn measurements_fetched(&self) -> u64 {
        self.measurements_fetched
    }

    /// Target downloads that have not arrived yet; they arrive in the order asked for.
    pub(crate) fn targets_on_their_way(&self) -> usize {
        self.jobs.iter().filter(|job| **job == Job::Target).count()
    }

    /// The downloader's last message, if it concerns `asker`.
    pub(crate) fn download_status(&self, asker: Asker) -> Option<&DownloadStatus> {
        self.status
            .as_ref()
            .filter(|status| status.job.concerns(asker))
    }

    /// The next dialog or search starts without the message of the last one, which is
    /// returned.
    pub(crate) const fn forget_download_status(&mut self) -> Option<DownloadStatus> {
        self.status.take()
    }

    /// Request the catalogue unless it is there or on its way. Call it when a dialog opens.
    pub(crate) fn ensure_catalogue(&mut self) -> Result<(), RefError> {
        let loaded = self
            .catalogue
            .as_ref()
            .is_some_and(|c| !c.sources.is_empty());
        if loaded || self.jobs.contains(&Job::Catalogue) {
            return Ok(());
        }
        self.send(DlCmd::Init, Job::Catalogue)
    }

    /// Fetch the site indexes again.
    pub(crate) fn refresh_catalogue(&mut self) -> Result<(), RefError> {
        self.send(DlCmd::Refresh, Job::Catalogue)
    }

    pub(crate) fn toggle_source(&mut self, id: &str) -> Result<(), RefError> {
        let source = self
            .catalogue
            .as_ref()
            .and_then(|c| c.sources.iter().find(|s| s.id == id));
        match source.map(|s| !s.enabled) {
            Some(on) => self.send(DlCmd::SetEnabled(id.to_owned(), on), Job::Sources),
            None => Ok(()),
        }
    }

    pub(crate) fn select_sources(&mut self, selection: SourceSelection) -> Result<(), RefError> {
        let command = match selection {
            SourceSelection::All => DlCmd::SetAll(true),
            SourceSelection::None => DlCmd::SetAll(false),
            SourceSelection::Default => DlCmd::SetDefault,
        };
        self.send(command, Job::Sources)
    }

    /// Models whose name contains `query`, for the browse and manage dialogs.
    pub(crate) fn browse_models(&self, query: &str) -> impl Iterator<Item = &ModelEntry> {
        let query = query.trim().to_lowercase();
        self.catalogue
            .iter()
            .flat_map(|c| &c.models)
            .filter(move |m| m.display.to_lowercase().contains(&query))
    }

    /// Target curves whose name contains `query`.
    pub(crate) fn browse_targets(&self, query: &str) -> impl Iterator<Item = &TargetEntry> {
        let query = query.trim().to_lowercase();
        self.catalogue
            .iter()
            .flat_map(|c| &c.targets)
            .filter(move |t| t.name.to_lowercase().contains(&query))
    }

    /// Download a measurement and show it. A later call, a local file or clearing the measurement
    /// makes an earlier download's result ignored.
    pub(crate) fn fetch_measurement(&mut self, model: &ModelEntry) -> Result<(), RefError> {
        self.abandon_fetches();
        self.send(DlCmd::Fetch(model.clone()), Job::Measurement)
    }

    /// Download a target curve into the library, without selecting it.
    pub(crate) fn fetch_target(&mut self, target: &TargetEntry) -> Result<(), RefError> {
        self.send(DlCmd::FetchTarget(target.clone()), Job::Target)
    }

    /// Download a measurement into the target library, without selecting it.
    pub(crate) fn fetch_measurement_as_target(
        &mut self,
        model: &ModelEntry,
    ) -> Result<(), RefError> {
        self.send(DlCmd::AddMeasurementTarget(model.clone()), Job::Target)
    }

    /// Ignore the results of measurement downloads still under way.
    fn abandon_fetches(&mut self) {
        for job in &mut self.jobs {
            if matches!(job, Job::Measurement | Job::TuneMeasurement) {
                *job = Job::Settled;
            }
        }
        if matches!(
            self.tune,
            TuneStage::Searching { .. } | TuneStage::Downloading { .. }
        ) {
            self.tune = TuneStage::Idle;
        }
    }

    // ── Events ─────────────────────────────────────────────────────────────

    /// Apply a background event. `daemon` is the newest daemon state, or `None` while
    /// disconnected. Returns `None` when nothing changed, as for the result of an abandoned job.
    pub(crate) fn handle(
        &mut self,
        event: RefEvent,
        daemon: Option<&DaemonState>,
    ) -> Option<RefUpdate> {
        match event {
            RefEvent::Fitted(outcome) => self.fit_finished(outcome, daemon),
            RefEvent::Download(DlEvent::Catalog(catalogue)) => {
                self.catalogue = Some(catalogue);
                self.continue_search();
                Some(RefUpdate::Changed)
            }
            RefEvent::Download(DlEvent::Status(message)) => {
                self.job_message.clone_from(&message);
                self.status = self.jobs.front().map(|&job| DownloadStatus {
                    text: message,
                    outcome: DownloadOutcome::Fine,
                    job,
                });
                Some(RefUpdate::Changed)
            }
            RefEvent::Download(DlEvent::Busy(true)) => {
                self.job_message.clear();
                Some(RefUpdate::Changed)
            }
            RefEvent::Download(DlEvent::Busy(false)) => self.job_finished(),
            RefEvent::Download(DlEvent::Fetched(fetched)) => self.measurement_arrived(fetched),
            RefEvent::Download(DlEvent::FetchedTarget { name, curve }) => {
                self.settle_job();
                Some(match self.add_target(&name, &curve) {
                    Ok(name) => RefUpdate::TargetAdded { name },
                    Err(e) => RefUpdate::Failed(e),
                })
            }
        }
    }

    /// Mark the running job as delivered and return what it was.
    fn settle_job(&mut self) -> Option<Job> {
        self.jobs
            .front_mut()
            .map(|job| std::mem::replace(job, Job::Settled))
    }

    fn measurement_arrived(&mut self, fetched: Fetched) -> Option<RefUpdate> {
        let name = fetched.name.clone();
        match self.settle_job()? {
            Job::Measurement => self.install(fetched),
            Job::TuneMeasurement => {
                self.install(fetched);
                self.fit_tune(name.clone());
            }
            Job::Catalogue | Job::Sources | Job::Target | Job::Settled => return None,
        }
        self.measurements_fetched += 1;
        Some(RefUpdate::MeasurementLoaded { name })
    }

    fn job_finished(&mut self) -> Option<RefUpdate> {
        let detail = std::mem::take(&mut self.job_message);
        match self.jobs.pop_front()? {
            Job::Measurement | Job::Target => {
                let detail = format!("{detail}. {}", way_out(&detail));
                if let Some(status) = &mut self.status {
                    status.text.clone_from(&detail);
                    status.outcome = DownloadOutcome::Failed;
                }
                Some(RefUpdate::Failed(RefError::Download { detail }))
            }
            Job::TuneMeasurement => {
                if let TuneStage::Downloading { model } = std::mem::take(&mut self.tune) {
                    let others = self.other_entries();
                    self.tune = TuneStage::Failed(TuneError::Download {
                        model,
                        detail,
                        others,
                    });
                }
                Some(RefUpdate::Changed)
            }
            Job::Catalogue => {
                // About its lists the downloader speaks up only when one did not come.
                if let Some(status) = self.status.as_mut().filter(|_| !detail.is_empty()) {
                    status.outcome = DownloadOutcome::Failed;
                }
                self.finish_search(detail);
                Some(RefUpdate::Changed)
            }
            Job::Sources | Job::Settled => Some(RefUpdate::Changed),
        }
    }

    // ── Auto-EQ ────────────────────────────────────────────────────────────

    pub(crate) const fn is_fitting(&self) -> bool {
        self.fit.is_some()
    }

    pub(crate) const fn can_auto_eq(&self) -> bool {
        self.state.measurement.is_some() && self.state.target.is_some() && self.fit.is_none()
    }

    /// Fit bands so the measurement matches the target, on a background thread. The result
    /// arrives as [`RefUpdate::Fitted`].
    pub(crate) fn auto_eq(&mut self) -> Result<(), RefError> {
        if self.fit.is_some() {
            return Err(RefError::FitRunning);
        }
        self.start_fit(FitFor::AutoEq)
    }

    /// Ignore the running fit's result. The optimiser itself cannot be interrupted, so its thread
    /// runs to the end.
    pub(crate) fn cancel_auto_eq(&mut self) {
        if let Some((_, FitFor::Tune)) = self.fit.take() {
            self.tune = TuneStage::Idle;
        }
    }

    fn start_fit(&mut self, purpose: FitFor) -> Result<(), RefError> {
        let measurement = self
            .state
            .measurement
            .as_ref()
            .ok_or(RefError::NoMeasurement)?;
        let target = self.state.target.as_ref().ok_or(RefError::NoTarget)?;
        let grid = resonance_autoeq::log_freqs();
        let on_grid = |curve: &RefCurve| -> Vec<f32> {
            grid.iter()
                .map(|&hz| curve.interp(f64::from(hz)) as f32)
                .collect()
        };
        let (target, measured) = (on_grid(target), on_grid(measurement));
        let smoothing = if self.state.measurement_iem {
            Smoothing::InEar
        } else {
            Smoothing::OverEar
        };
        let id = FitId(self.fits_started);
        let emit = Arc::clone(&self.emit);
        std::thread::Builder::new()
            .name("resonance-autoeq".into())
            .spawn(move || {
                let fit = resonance_autoeq::run(
                    &target,
                    &measured,
                    AUTO_EQ_BANDS,
                    smoothing,
                    AUTO_EQ_STEPS,
                );
                emit(RefEvent::Fitted(FitOutcome {
                    id,
                    preamp_db: fit.preamp_db,
                    bands: fit.filters.iter().map(fitted_band).collect(),
                }));
            })
            .map_err(RefError::Spawn)?;
        self.fits_started += 1;
        self.fit = Some((id, purpose));
        Ok(())
    }

    /// The measurement or the target changed: a fit under way answers a question nobody asks now.
    fn fit_inputs_changed(&mut self) {
        self.unsaved = true;
        self.cancel_auto_eq();
    }

    fn fit_finished(
        &mut self,
        outcome: FitOutcome,
        daemon: Option<&DaemonState>,
    ) -> Option<RefUpdate> {
        let (_, purpose) = self.fit.take_if(|(id, _)| *id == outcome.id)?;
        let failed = daemon.is_none() && !outcome.bands.is_empty();
        if purpose == FitFor::Tune
            && let TuneStage::Fitting { model } = std::mem::take(&mut self.tune)
        {
            self.tune = if failed {
                TuneStage::Failed(RefError::NotConnected.into())
            } else {
                TuneStage::Done { model }
            };
        }
        if outcome.bands.is_empty() {
            return Some(RefUpdate::NothingToCorrect);
        }
        let Some(daemon) = daemon else {
            return Some(RefUpdate::Failed(RefError::NotConnected));
        };
        Some(RefUpdate::Fitted {
            bands: outcome.bands.len(),
            command: Command::ApplyState {
                preamp_db: outcome.preamp_db,
                enabled: true,
                bands: outcome.bands,
                effects: daemon.effects.clone(),
            },
        })
    }

    // ── Tune for me ────────────────────────────────────────────────────────

    pub(crate) const fn tune_stage(&self) -> &TuneStage {
        &self.tune
    }

    /// Catalogue models that match a typed headphone name, best first. Spaces, case and
    /// punctuation do not matter ("hd650" finds "Sennheiser HD 650").
    pub(crate) fn search_models(&self, query: &str, limit: usize) -> Vec<&ModelEntry> {
        let query = SearchQuery::new(query);
        let mut found: Vec<_> = self
            .catalogue
            .iter()
            .flat_map(|c| &c.models)
            .filter_map(|m| query.rank(&m.display).map(|rank| (rank, m)))
            .collect();
        found.sort_by_key(|&(rank, _)| rank);
        found.into_iter().take(limit).map(|(_, m)| m).collect()
    }

    /// Whether anything else in the list goes by the name of the entry being tuned.
    fn other_entries(&self) -> OtherEntries {
        let Some(tried) = &self.tune_entry else {
            return OtherEntries::NotListed;
        };
        let another = self
            .search_models(&tried.display, usize::MAX)
            .into_iter()
            .any(|m| (&m.base_url, &m.file) != (&tried.base_url, &tried.file));
        if another {
            OtherEntries::Listed
        } else {
            OtherEntries::NotListed
        }
    }

    /// Tune for the best match of a typed name, loading the catalogue first when needed.
    pub(crate) fn tune_by_name(&mut self, query: &str) {
        self.cancel_tune();
        self.tune_entry = None;
        self.tune = TuneStage::Searching {
            query: query.trim().to_owned(),
        };
        self.continue_search();
        if !matches!(self.tune, TuneStage::Searching { .. }) {
            return;
        }
        if let Err(e) = self.ensure_catalogue() {
            self.tune = TuneStage::Failed(e.into());
        } else if !self.jobs.contains(&Job::Catalogue) {
            self.finish_search(String::new());
        }
    }

    /// Download this model's measurement, then fit the EQ to the selected target. Without a
    /// target the Harman curve for the headphone type is selected.
    pub(crate) fn tune_with(&mut self, model: &ModelEntry) {
        self.cancel_tune();
        self.abandon_fetches();
        self.tune_entry = Some(model.clone());
        self.tune = match self.send(DlCmd::Fetch(model.clone()), Job::TuneMeasurement) {
            Ok(()) => TuneStage::Downloading {
                model: model.display.clone(),
            },
            Err(e) => TuneStage::Failed(e.into()),
        };
    }

    /// Run a failed tune again, for the entry it was for. A run that found none looks for `typed`.
    pub(crate) fn retry_tune(&mut self, typed: &str) {
        match self.tune_entry.clone() {
            Some(model) => self.tune_with(&model),
            None => self.tune_by_name(typed),
        }
    }

    /// Stop, or dismiss a finished or failed run.
    pub(crate) fn cancel_tune(&mut self) {
        for job in &mut self.jobs {
            if *job == Job::TuneMeasurement {
                *job = Job::Settled;
            }
        }
        self.fit.take_if(|(_, purpose)| *purpose == FitFor::Tune);
        self.tune = TuneStage::Idle;
    }

    /// Go on with a waiting search if the catalogue has a match.
    fn continue_search(&mut self) {
        let TuneStage::Searching { query } = &self.tune else {
            return;
        };
        if let Some(model) = self.search_models(query, 1).first().copied().cloned() {
            self.tune_with(&model);
        }
    }

    /// The catalogue is as complete as it gets: a search still waiting has failed.
    fn finish_search(&mut self, detail: String) {
        let empty = self.catalogue.as_ref().is_none_or(|c| c.models.is_empty());
        match std::mem::take(&mut self.tune) {
            TuneStage::Searching { query } => {
                self.tune = TuneStage::Failed(if empty {
                    TuneError::CatalogueUnavailable { detail }
                } else {
                    TuneError::NoMatch { query }
                });
            }
            other => self.tune = other,
        }
    }

    fn fit_tune(&mut self, model: String) {
        if self.state.target.is_none() {
            let name = if self.state.measurement_iem {
                DEFAULT_IN_EAR_TARGET
            } else {
                DEFAULT_OVER_EAR_TARGET
            };
            self.state.set_target(TargetSel::File(name.to_owned()));
        }
        self.tune = match self.start_fit(FitFor::Tune) {
            Ok(()) => TuneStage::Fitting { model },
            Err(e) => TuneStage::Failed(e.into()),
        };
    }

    // ── Profiles ───────────────────────────────────────────────────────────
    // A profile keeps its measurement here and the names of measurement and target in the
    // settings. Names are the ones the daemon uses, and the hooks run after the daemon confirmed
    // the operation.

    pub(crate) fn selection(&self) -> Selection {
        Selection {
            measurement: self.state.measurement_bundle(),
            target: self.state.target_sel.clone(),
        }
    }

    /// Undo or redo went back to a sound that had `selection` on screen.
    pub(crate) fn show(&mut self, selection: Selection) {
        self.abandon_fetches();
        self.state.apply_measurement_bundle(selection.measurement);
        // The library may have lost the target since.
        if self.is_selectable(&selection.target) {
            self.state.set_target(selection.target);
        }
        self.fit_inputs_changed();
    }

    fn is_selectable(&self, target: &TargetSel) -> bool {
        self.target_options()
            .iter()
            .any(|(_, option)| option == target)
    }

    /// `profile` became the current one: show what is `remembered` for it. A profile without
    /// that shows the measurement an older version kept with it, and else what is on screen.
    /// Returns what is remembered but gone, in words; the screen keeps what it shows for those.
    pub(crate) fn on_profile_loaded(
        &mut self,
        profile: &str,
        remembered: Option<&ProfileReference>,
    ) -> Vec<String> {
        self.abandon_fetches();
        let kept = self.state.profile_meas.get(profile).cloned();
        let mut gone = Vec::new();
        match remembered {
            None => {
                if kept.is_some() {
                    self.state.apply_measurement_bundle(kept);
                }
            }
            Some(names) => {
                match (&names.measurement, kept) {
                    (None, _) => self.state.clear_measurement(),
                    (Some(_), Some(kept)) => self.state.apply_measurement_bundle(Some(kept)),
                    (Some(name), None) => gone.push(format!("measurement \u{201c}{name}\u{201d}")),
                }
                // The first option is "None", which a file could be called too.
                let mut targets = self.target_options().into_iter().skip(1);
                match &names.target {
                    None => self.state.set_target(TargetSel::None),
                    Some(label) => match targets.find(|(option, _)| option == label) {
                        Some((_, target)) => self.state.set_target(target),
                        None => gone.push(format!("target \u{201c}{label}\u{201d}")),
                    },
                }
            }
        }
        self.fit_inputs_changed();
        gone
    }

    /// The measurement on screen belongs to `profile` from now on; none drops the one it had.
    pub(crate) fn keep_measurement_for(&mut self, profile: &str) {
        self.state.store_measurement_for(profile);
        self.unsaved = true;
    }

    pub(crate) fn on_profile_renamed(&mut self, from: &str, to: &str) {
        self.state.rename_profile_meas(from, to);
        self.unsaved = true;
    }

    pub(crate) fn on_profile_duplicated(&mut self, from: &str, to: &str) {
        self.state.duplicate_profile_meas(from, to);
        self.unsaved = true;
    }

    pub(crate) fn on_profile_deleted(&mut self, name: &str) {
        self.state.remove_profile_meas(name);
        self.unsaved = true;
    }

    /// For tests of views: requests go to the returned receiver instead of a worker thread.
    #[cfg(test)]
    pub(crate) fn fake_downloader(&mut self) -> std::sync::mpsc::Receiver<DlCmd> {
        let (commands, requests) = std::sync::mpsc::channel();
        self.downloads = Some(commands);
        requests
    }

    // ── Demo ───────────────────────────────────────────────────────────────

    /// `RESONANCE_DEMO`: a synthetic measurement against the first target, with bounds.
    pub(crate) fn apply_demo(&mut self) {
        self.install(Fetched {
            name: "Sennheiser HD 660S".to_owned(),
            iem: false,
            left: RefCurve::from_points(demo_measurement()),
            right: None,
        });
        self.state.show_bounds = true;
        if let Some((_, target)) = self
            .target_options()
            .into_iter()
            .find(|(_, target)| *target != TargetSel::None)
        {
            self.select_target(target);
        }
    }

    /// `RESONANCE_DEMO_REF`: the first local curve as the measurement, with bounds.
    pub(crate) fn apply_demo_reference(&mut self, view: DemoView) -> Result<(), RefError> {
        let dir = resonance_ipc::paths::user_curve_dir();
        let first = std::fs::read_dir(&dir)
            .map_err(|source| RefError::ReadCurve { path: dir, source })?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "txt"))
            .min()
            .ok_or(RefError::NoMeasurement)?;
        self.load_measurement(&first)?;
        self.state.normalized = view == DemoView::Normalized;
        self.state.show_bounds = true;
        Ok(())
    }
}

/// The view `RESONANCE_DEMO_REF` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DemoView {
    Normalized,
    Raw,
}

impl DemoView {
    pub(crate) fn from_env_value(value: &str) -> Self {
        if value == "raw" {
            Self::Raw
        } else {
            Self::Normalized
        }
    }
}

/// A plausible headphone measurement: 96 points around 84 dB with a bass lift and a presence hump.
pub(crate) fn demo_measurement() -> Vec<(f64, f64)> {
    (0..96)
        .map(|i| {
            let hz = 20.0 * 1000f64.powf(f64::from(i) / 95.0);
            let hump = (hz.log10() - 2700f64.log10()) / 0.22;
            let db = 84.0 + 4.0 / (1.0 + (hz / 110.0).powi(2)) + 3.0 * (-hump.powi(2)).exp()
                - 4.0 / (1.0 + (1500.0 / hz).powi(3));
            (hz, db)
        })
        .collect()
}

// ── Helpers ────────────────────────────────────────────────────────────────

fn mean_offset(curve: &RefCurve) -> f64 {
    curve.norm_offset_mean(ViewRange::FULL.lo(), ViewRange::FULL.hi())
}

const fn fitted_band(filter: &resonance_autoeq::EqFilter) -> BandState {
    BandState {
        band_type: match filter.kind {
            BandKind::Peak => BandType::Peaking,
            BandKind::LowShelf => BandType::LowShelf,
            BandKind::HighShelf => BandType::HighShelf,
        },
        freq: filter.freq,
        gain_db: filter.gain_db,
        q: filter.q,
        enabled: true,
        channels: ChannelMask::ALL,
        slope_db_oct: resonance_ipc::default_slope_db_oct(),
        scope: BandScope::Stereo,
        dynamics: None,
    }
}

fn read_curve(path: &Path) -> Result<RefCurve, RefError> {
    let failed = |source| RefError::ReadCurve {
        path: path.to_owned(),
        source,
    };
    // Opening a pipe would wait for its writer.
    if !std::fs::metadata(path).map_err(failed)?.is_file() {
        return Err(RefError::NotACurve {
            path: path.to_owned(),
        });
    }
    // shortcut: a dead network mount still blocks the window, read on the file worker if it matters
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_CURVE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_CURVE_BYTES {
        return Err(RefError::CurveTooLarge {
            path: path.to_owned(),
        });
    }
    // Exports from other tools are not always UTF-8; only the numbers matter.
    RefCurve::parse(&String::from_utf8_lossy(&bytes)).ok_or_else(|| RefError::NotACurve {
        path: path.to_owned(),
    })
}

fn file_stem(path: &Path, fallback: &str) -> String {
    path.file_stem()
        .map_or_else(|| fallback.into(), |s| s.to_string_lossy().into_owned())
}

/// Write to a temporary file beside `path`, then rename, so a crash never leaves half a file.
fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MatchQuality {
    /// The query is the whole name.
    Exact,
    /// It is a run of whole words ("hd650" in "Sennheiser HD 650").
    WholeWords,
    /// It starts such a run ("hd6").
    WordStart,
    /// Every typed word occurs somewhere.
    Anywhere,
}

struct SearchQuery {
    words: Vec<String>,
    joined: String,
}

impl SearchQuery {
    fn new(text: &str) -> Self {
        let words = words(text);
        Self {
            joined: words.concat(),
            words,
        }
    }

    /// Match quality, then name length: the plain model comes before its variants.
    fn rank(&self, name: &str) -> Option<(MatchQuality, usize)> {
        if self.words.is_empty() {
            return None;
        }
        let name_words = words(name);
        let joined = name_words.concat();
        let run_quality = |start: usize| {
            let mut run = String::new();
            for word in name_words.iter().skip(start) {
                run.push_str(word);
                if run == self.joined {
                    return Some(MatchQuality::WholeWords);
                }
                if run.starts_with(&self.joined) {
                    return Some(MatchQuality::WordStart);
                }
            }
            None
        };
        let quality = if joined == self.joined {
            MatchQuality::Exact
        } else if let Some(quality) = (0..name_words.len()).filter_map(run_quality).min() {
            quality
        } else if self.words.iter().all(|w| joined.contains(w.as_str())) {
            MatchQuality::Anywhere
        } else {
            return None;
        };
        Some((quality, joined.len()))
    }
}

#[cfg(test)]
mod tests;
