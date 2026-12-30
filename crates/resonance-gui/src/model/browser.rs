//! File browser behind the load, import and export dialogs. The state here never
//! touches the disk: listing and previews run on a worker thread and come back
//! as events, so a slow or dead mount cannot freeze the window.

use super::event::AppEvent;
use super::format;
use super::profiles::{ProfileName, default_band, read_profile, with_causes};
use crate::curve::{CurvePoint, Response, ViewRange};
use async_channel::Sender as EventSender;
use resonance_dsp::filter::FilterType;
use resonance_ipc::{BandState, FxEffectId, paths};
use resonance_preset::{apo::parse_apo, fac::parse_fac, graphic::graphic_eq_summary};
use std::collections::HashSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};

const PRESET_EXTS: &[&str] = &["fac", "txt", "toml"];
/// WAV impulse responses.
pub(crate) const IR_EXTS: &[&str] = &["wav"];
const PREVIEW_BANDS: usize = 16;
const PREVIEW_LINES: usize = 30;
const PREVIEW_CURVE_POINTS: usize = 160;
/// The rate a preview's curve is drawn for; the file does not name one.
const PREVIEW_RATE: f64 = 48_000.0;
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024;
/// Shared by all dialogs, so an answer for a closed one never fits the next.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExportSource {
    /// The live chain as a profile `.toml`.
    Live,
    /// A saved profile as `.toml`.
    Saved(String),
    /// The live bands and preamp as an APO `.txt`.
    Apo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Purpose {
    LoadPreset,
    /// A preset too, but only a file in this program's own format.
    LoadProfile,
    LoadIr,
    LoadMeasurement,
    ImportTarget,
    Export(ExportSource),
}

impl Purpose {
    pub(crate) const fn title(&self) -> &'static str {
        match self {
            Self::LoadPreset => "Load preset",
            Self::LoadProfile => "Load profile",
            Self::LoadIr => "Load impulse response",
            Self::LoadMeasurement => "Load measurement file",
            Self::ImportTarget => "Import target curve",
            Self::Export(ExportSource::Apo) => "Export as EqualizerAPO text",
            Self::Export(_) => "Export profile",
        }
    }

    pub(crate) const fn has_preview(&self) -> bool {
        matches!(self, Self::LoadPreset | Self::LoadProfile | Self::LoadIr)
    }

    pub(crate) const fn is_save(&self) -> bool {
        matches!(self, Self::Export(_))
    }

    /// Extension of the file an export writes, with its dot.
    pub(crate) const fn save_suffix(&self) -> &'static str {
        match self {
            Self::Export(ExportSource::Apo) => ".txt",
            _ => ".toml",
        }
    }

    const fn filter(&self) -> Filter {
        match self {
            Self::LoadPreset => Filter::Only(PRESET_EXTS),
            Self::LoadProfile => Filter::Only(&["toml"]),
            Self::LoadIr => Filter::Only(IR_EXTS),
            Self::LoadMeasurement | Self::ImportTarget | Self::Export(_) => Filter::Everything,
        }
    }

    fn start(&self) -> (PathBuf, Missing) {
        match self {
            Self::LoadPreset | Self::LoadProfile | Self::Export(_) => {
                (paths::user_preset_dir(), Missing::Create)
            }
            Self::LoadIr => (home_dir(), Missing::UseParent),
            Self::LoadMeasurement | Self::ImportTarget => {
                (paths::user_curve_dir(), Missing::Create)
            }
        }
    }
}

/// Which files a listing shows. Folders always show, dotfiles never do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Filter {
    /// The files are looked at too: what cannot be used is not picked.
    Only(&'static [&'static str]),
    Everything,
}

impl Filter {
    const fn checks_files(self) -> bool {
        matches!(self, Self::Only(_))
    }

    /// Why the file cannot be picked, if it cannot.
    fn problem_with(self, path: &Path) -> Option<String> {
        let Self::Only(exts) = self else {
            return None;
        };
        if has_ext(path, exts) {
            return read_preview(path).problem;
        }
        let kinds: Vec<String> = exts.iter().map(|ext| format!(".{ext}")).collect();
        Some(format!(
            "Wrong type of file: this dialog loads {} files",
            kinds.join(", ")
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Missing {
    Create,
    UseParent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemKind {
    /// The `..` row.
    Parent,
    Folder,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) kind: ItemKind,
}

/// Work for the file thread. Tickets let the browser ignore outdated answers.
#[derive(Debug)]
pub(crate) enum FsJob {
    List {
        ticket: u64,
        dir: PathBuf,
        missing: Missing,
        filter: Filter,
    },
    /// A path typed by the user: a folder, a file, or nonsense.
    Typed {
        ticket: u64,
        text: String,
        filter: Filter,
    },
    Preview {
        ticket: u64,
        path: PathBuf,
    },
}

#[derive(Debug)]
pub(crate) struct FsEvent {
    ticket: u64,
    body: FsBody,
}

#[derive(Debug)]
enum FsBody {
    Listed(Listing),
    TypedFile(PathBuf),
    Failed(String),
    Previewed(Preview),
}

/// What the preview pane shows for a file.
#[derive(Debug, Default)]
struct Preview {
    lines: Vec<String>,
    /// Response of the file's bands; empty when it has none to draw.
    curve: Vec<CurvePoint>,
    /// Why the file cannot be used.
    problem: Option<String>,
}

impl Preview {
    /// Of a file that cannot be used, with the start of its `text`.
    fn unusable(problem: String, text: &str) -> Self {
        let start = text.lines().take(PREVIEW_LINES).map(str::to_owned);
        Self {
            lines: [problem.clone(), String::new()]
                .into_iter()
                .chain(start)
                .collect(),
            curve: Vec::new(),
            problem: Some(problem),
        }
    }
}

#[derive(Debug)]
struct Listing {
    dir: PathBuf,
    items: Vec<Item>,
    /// Every file name in the folder, hidden and filtered ones too.
    names: HashSet<String>,
}

pub(crate) struct Browser {
    jobs: Sender<FsJob>,
    filter: Filter,
    cwd: PathBuf,
    all: Vec<Item>,
    names: HashSet<String>,
    entries: Vec<Item>,
    cursor: usize,
    preview: Preview,
    search: String,
    error: Option<String>,
    /// Set while a folder is being read.
    list_ticket: Option<u64>,
    preview_ticket: Option<u64>,
    /// The highlighted file was picked before its preview was there.
    picked: bool,
}

impl Browser {
    pub(crate) fn new(
        jobs: Sender<FsJob>,
        start: PathBuf,
        missing: Missing,
        filter: Filter,
    ) -> Self {
        let mut browser = Self {
            jobs,
            filter,
            cwd: start.clone(),
            all: Vec::new(),
            names: HashSet::new(),
            entries: Vec::new(),
            cursor: 0,
            preview: Preview::default(),
            search: String::new(),
            error: None,
            list_ticket: None,
            preview_ticket: None,
            picked: false,
        };
        browser.list(start, missing);
        browser
    }

    pub(crate) fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// Visible rows, `..` first.
    pub(crate) fn entries(&self) -> &[Item] {
        &self.entries
    }

    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn selected(&self) -> Option<&Item> {
        self.entries.get(self.cursor)
    }

    pub(crate) fn preview(&self) -> &[String] {
        &self.preview.lines
    }

    /// The previewed file's response as `(log10 Hz, dB)` over 20 Hz to 20 kHz.
    pub(crate) fn preview_curve(&self) -> &[CurvePoint] {
        &self.preview.curve
    }

    /// Why the highlighted file cannot be used.
    fn problem(&self) -> Option<&String> {
        let checked = self.filter.checks_files();
        self.preview.problem.as_ref().filter(|_| checked)
    }

    /// The highlighted file, once its preview shows that it can be used. Until then
    /// nothing, and [`Self::apply`] returns it.
    fn pick(&mut self) -> Option<PathBuf> {
        let item = self.selected().filter(|item| item.kind == ItemKind::File)?;
        let path = item.path.clone();
        if self.filter.checks_files() && self.preview_ticket.is_some() {
            self.picked = true;
            return None;
        }
        if let Some(problem) = self.problem() {
            self.error = Some(problem.clone());
            return None;
        }
        Some(path)
    }

    pub(crate) fn search(&self) -> &str {
        &self.search
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) const fn is_loading(&self) -> bool {
        self.list_ticket.is_some()
    }

    /// Case-insensitive name filter.
    pub(crate) fn set_search(&mut self, text: impl Into<String>) {
        self.search = text.into();
        self.refilter();
    }

    pub(crate) fn select(&mut self, index: usize) {
        if index < self.entries.len() {
            self.cursor = index;
            self.request_preview();
        }
    }

    /// Move the highlight, clamped to the list.
    pub(crate) fn move_cursor(&mut self, delta: isize) {
        let last = self.entries.len().saturating_sub(1);
        self.select(self.cursor.saturating_add_signed(delta).min(last));
    }

    pub(crate) fn go_to_parent(&mut self) {
        if let Some(parent) = self.cwd.parent() {
            self.navigate(parent.to_owned());
        }
    }

    pub(crate) fn go_home(&mut self) {
        self.navigate(home_dir());
    }

    pub(crate) fn navigate(&mut self, dir: PathBuf) {
        self.list(dir, Missing::UseParent);
    }

    /// The preset library, created if missing.
    pub(crate) fn go_to_library(&mut self) {
        self.list(paths::user_preset_dir(), Missing::Create);
    }

    /// The curve library, created if missing.
    pub(crate) fn go_to_curves(&mut self) {
        self.list(paths::user_curve_dir(), Missing::Create);
    }

    /// Enter in the path field.
    pub(crate) fn go_to_typed(&mut self, text: &str) {
        let ticket = next_ticket();
        self.list_ticket = Some(ticket);
        self.submit(FsJob::Typed {
            ticket,
            text: text.to_owned(),
            filter: self.filter,
        });
    }

    /// Enter a folder, or return the file to use as [`Self::pick`] does.
    pub(crate) fn activate(&mut self, index: usize) -> Option<PathBuf> {
        let item = self.entries.get(index)?;
        let path = item.path.clone();
        match item.kind {
            ItemKind::File => {
                if index != self.cursor {
                    self.select(index);
                }
                self.pick()
            }
            ItemKind::Parent | ItemKind::Folder => {
                self.navigate(path);
                None
            }
        }
    }

    fn contains_file(&self, name: &str) -> bool {
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            let name = name.to_lowercase();
            self.names.iter().any(|n| n.to_lowercase() == name)
        } else {
            self.names.contains(name)
        }
    }

    /// Take a worker answer. Returns the file when the typed path named one, or when it was
    /// picked before.
    pub(crate) fn apply(&mut self, event: FsEvent) -> Option<PathBuf> {
        let FsEvent { ticket, body } = event;
        if let FsBody::Previewed(preview) = body {
            if self.preview_ticket == Some(ticket) {
                self.preview_ticket = None;
                self.preview = preview;
                if std::mem::take(&mut self.picked) {
                    return self.pick();
                }
            }
            return None;
        }
        if self.list_ticket != Some(ticket) {
            return None;
        }
        self.list_ticket = None;
        self.error = None;
        match body {
            FsBody::Listed(listing) => {
                self.cwd = listing.dir;
                self.all = listing.items;
                self.names = listing.names;
                self.search.clear();
                self.cursor = 0;
                self.refilter();
            }
            FsBody::TypedFile(path) => return Some(path),
            FsBody::Failed(message) => self.error = Some(message),
            FsBody::Previewed(_) => {}
        }
        None
    }

    fn list(&mut self, dir: PathBuf, missing: Missing) {
        let ticket = next_ticket();
        self.list_ticket = Some(ticket);
        self.submit(FsJob::List {
            ticket,
            dir,
            missing,
            filter: self.filter,
        });
    }

    fn submit(&mut self, job: FsJob) {
        if self.jobs.send(job).is_err() {
            self.list_ticket = None;
            self.preview_ticket = None;
            self.error = Some("File access is not available".to_owned());
        }
    }

    fn refilter(&mut self) {
        let search = self.search.to_lowercase();
        let parent = self.cwd.parent().map(|p| Item {
            name: "..".to_owned(),
            path: p.to_owned(),
            kind: ItemKind::Parent,
        });
        self.entries = parent
            .into_iter()
            .chain(
                self.all
                    .iter()
                    .filter(|i| i.name.to_lowercase().contains(&search))
                    .cloned(),
            )
            .collect();
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
        self.request_preview();
    }

    fn request_preview(&mut self) {
        self.preview_ticket = None;
        self.picked = false;
        self.error = None;
        self.preview.curve.clear();
        self.preview.problem = None;
        self.preview.lines = match self.entries.get(self.cursor) {
            Some(item) => match item.kind {
                ItemKind::Parent => vec!["↑ parent directory".to_owned()],
                ItemKind::Folder => vec![format!("▸ {}/", item.name)],
                ItemKind::File => {
                    let path = item.path.clone();
                    let ticket = next_ticket();
                    self.preview_ticket = Some(ticket);
                    self.submit(FsJob::Preview { ticket, path });
                    Vec::new()
                }
            },
            None => vec!["(nothing selected)".to_owned()],
        };
    }
}

fn next_ticket() -> u64 {
    NEXT_TICKET.fetch_add(1, Ordering::Relaxed)
}

/// An open file dialog: what it is for, where it is, and the name being typed.
pub(crate) struct FileDialog {
    purpose: Purpose,
    pub(crate) browser: Browser,
    /// Export only: the file name without its extension.
    pub(crate) filename: String,
}

/// What the dialog's main button would do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choice {
    Nothing,
    Load(PathBuf),
    Save(PathBuf),
    /// As `Save`, but a file of that name exists.
    Overwrite(PathBuf),
}

impl FileDialog {
    /// Starts in `folder`, or where the purpose says.
    pub(super) fn open(
        jobs: Sender<FsJob>,
        purpose: Purpose,
        filename: String,
        folder: Option<PathBuf>,
    ) -> Self {
        let (start, missing) =
            folder.map_or_else(|| purpose.start(), |dir| (dir, Missing::UseParent));
        Self::open_at(jobs, purpose, filename, start, missing)
    }

    pub(super) fn open_at(
        jobs: Sender<FsJob>,
        purpose: Purpose,
        filename: String,
        start: PathBuf,
        missing: Missing,
    ) -> Self {
        Self {
            browser: Browser::new(jobs, start, missing, purpose.filter()),
            purpose,
            filename,
        }
    }

    pub(crate) const fn purpose(&self) -> &Purpose {
        &self.purpose
    }

    /// Click on a row. In an export this copies the file's name into the name field.
    pub(crate) fn select(&mut self, index: usize) {
        self.browser.select(index);
        if self.purpose.is_save()
            && let Some(item) = self.browser.selected()
            && item.kind == ItemKind::File
        {
            self.filename = stem(&item.path);
        }
    }

    pub(crate) fn choice(&self) -> Choice {
        if !self.purpose.is_save() {
            return match self.browser.selected() {
                Some(item) if item.kind == ItemKind::File && self.browser.problem().is_none() => {
                    Choice::Load(item.path.clone())
                }
                _ => Choice::Nothing,
            };
        }
        // Until the folder is read, nobody knows which names are taken.
        if self.browser.is_loading() {
            return Choice::Nothing;
        }
        let suffix = self.purpose.save_suffix();
        let typed = self.filename.trim();
        let Ok(name) = ProfileName::parse(typed.strip_suffix(suffix).unwrap_or(typed)) else {
            return Choice::Nothing;
        };
        let file = format!("{name}{suffix}");
        let path = self.browser.cwd.join(&file);
        if self.browser.contains_file(&file) {
            Choice::Overwrite(path)
        } else {
            Choice::Save(path)
        }
    }

    /// The file to load now; one that is still being looked at comes from [`Self::apply`].
    pub(super) fn pick(&mut self) -> Option<PathBuf> {
        self.browser.pick()
    }

    /// Returns the file to load when the typed path named one, or when it was picked before.
    pub(crate) fn apply(&mut self, event: FsEvent) -> Option<PathBuf> {
        let file = self.browser.apply(event)?;
        if !self.purpose.is_save() {
            return Some(file);
        }
        self.filename = stem(&file);
        if let Some(dir) = file.parent() {
            self.browser.navigate(dir.to_owned());
        }
        None
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map_or_default(|s| s.to_string_lossy().into_owned())
}

pub(crate) fn spawn(jobs: Receiver<FsJob>, events: EventSender<AppEvent>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("resonance-files".into())
        .spawn(move || {
            for job in jobs {
                if events.send_blocking(AppEvent::Files(run_job(job))).is_err() {
                    break;
                }
            }
        })
        .map(drop)
}

pub(super) fn run_job(job: FsJob) -> FsEvent {
    match job {
        FsJob::List {
            ticket,
            dir,
            missing,
            filter,
        } => {
            // On failure the nearest existing parent opens instead.
            let _created = missing == Missing::Create && std::fs::create_dir_all(&dir).is_ok();
            FsEvent {
                ticket,
                body: list_dir(first_existing_dir(&dir), filter),
            }
        }
        FsJob::Typed {
            ticket,
            text,
            filter,
        } => {
            let path = expand_tilde(&text);
            let body = if path.is_dir() {
                list_dir(path, filter)
            } else if path.is_file() {
                match filter.problem_with(&path) {
                    Some(problem) => FsBody::Failed(problem),
                    None => FsBody::TypedFile(path),
                }
            } else {
                FsBody::Failed("No such file or folder".to_owned())
            };
            FsEvent { ticket, body }
        }
        FsJob::Preview { ticket, path } => FsEvent {
            ticket,
            body: FsBody::Previewed(read_preview(&path)),
        },
    }
}

fn first_existing_dir(start: &Path) -> PathBuf {
    start
        .ancestors()
        .find(|p| p.is_dir())
        .map_or_else(home_dir, Path::to_owned)
}

pub(crate) fn home_dir() -> PathBuf {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn expand_tilde(text: &str) -> PathBuf {
    let text = text.trim();
    match text.strip_prefix('~') {
        Some("") => home_dir(),
        Some(rest) if rest.starts_with('/') => home_dir().join(rest.trim_start_matches('/')),
        _ => PathBuf::from(text),
    }
}

fn list_dir(dir: PathBuf, filter: Filter) -> FsBody {
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => return FsBody::Failed(format!("Cannot open this folder: {e}")),
    };
    let mut names = HashSet::new();
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        // follows links, unlike `DirEntry::file_type`
        let kind = if path.is_dir() {
            ItemKind::Folder
        } else {
            ItemKind::File
        };
        names.insert(name.clone());
        let listed = match (kind, filter) {
            (ItemKind::File, Filter::Only(exts)) => has_ext(&path, exts),
            _ => true,
        };
        if listed && !name.starts_with('.') {
            items.push(Item { name, path, kind });
        }
    }
    items.sort_by_cached_key(|i| (i.kind == ItemKind::File, i.name.to_lowercase()));
    FsBody::Listed(Listing { dir, items, names })
}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension()
        .is_some_and(|e| exts.iter().any(|ext| e.eq_ignore_ascii_case(ext)))
}

/// Summary and response of a preset, profile or impulse response.
fn read_preview(path: &Path) -> Preview {
    let text_only = |lines| Preview {
        lines,
        curve: Vec::new(),
        problem: None,
    };
    if has_ext(path, IR_EXTS) {
        return match preview_wav(path) {
            Ok(lines) => text_only(lines),
            Err(e) => Preview::unusable(format!("Cannot read WAV: {e}"), ""),
        };
    }
    if has_ext(path, &["toml"]) {
        return match read_profile(path) {
            Ok(p) => {
                let mut out = vec![
                    "Resonance profile".to_owned(),
                    format!("preamp {}", format::gain(p.preamp_db)),
                    String::new(),
                ];
                push_bands(&mut out, &p.bands);
                Preview {
                    lines: out,
                    curve: preview_curve(&p.bands),
                    problem: None,
                }
            }
            Err(e) => Preview::unusable(with_causes(&e), ""),
        };
    }
    let mut text = String::new();
    let read = std::fs::File::open(path)
        .and_then(|file| file.take(MAX_PREVIEW_BYTES).read_to_string(&mut text));
    if read.is_err() {
        return Preview::unusable("Cannot read file".to_owned(), "");
    }
    // Importing a GraphicEQ curve runs a slow fit, so only describe it here.
    if let Some(lines) = preview_graphic_eq(&text) {
        return text_only(lines);
    }
    let parsed = if has_ext(path, &["fac"]) {
        parse_fac(&text).map_err(|e| with_causes(&e))
    } else {
        parse_apo(&text).map_err(|e| with_causes(&e))
    };
    match parsed {
        // The text parser skips what it does not know, so any text is a preset to it.
        Ok(preset) if sets_nothing(&preset) => {
            let name = path.file_name().unwrap_or_default().display();
            let problem = format!("Not a preset: no bands, preamp or effects in {name}");
            Preview::unusable(problem, &text)
        }
        Ok(preset) => Preview {
            lines: preview_preset(&preset),
            curve: preview_curve(&preset_bands(&preset)),
            problem: None,
        },
        Err(e) => Preview::unusable(format!("Parse error: {e}"), &text),
    }
}

fn sets_nothing(preset: &resonance_preset::model::Preset) -> bool {
    let fx = &preset.effects;
    preset.bands.is_empty()
        && preset.preamp_db == 0.0
        && preset.convolution.is_none()
        && ![
            &fx.fidelity,
            &fx.ambience,
            &fx.surround,
            &fx.dynamic_boost,
            &fx.bass,
        ]
        .into_iter()
        .any(|effect| effect.enabled)
}

fn preview_curve(bands: &[BandState]) -> Vec<CurvePoint> {
    if bands.is_empty() {
        return Vec::new();
    }
    Response::of(bands, PREVIEW_RATE).trace(ViewRange::FULL, PREVIEW_CURVE_POINTS)
}

fn preset_bands(preset: &resonance_preset::model::Preset) -> Vec<BandState> {
    preset
        .bands
        .iter()
        .map(|b| BandState {
            band_type: FilterType::from(b.filter_type).into(),
            freq: b.freq,
            gain_db: b.gain_db,
            q: b.q,
            enabled: b.enabled && preset.eq_enabled,
            ..default_band()
        })
        .collect()
}

fn preview_wav(path: &Path) -> Result<Vec<String>, hound::Error> {
    let reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let frames = reader.duration();
    let seconds = f64::from(frames) / f64::from(spec.sample_rate.max(1));
    let sample = match spec.sample_format {
        hound::SampleFormat::Float => "float",
        hound::SampleFormat::Int => "int",
    };
    Ok(vec![
        "WAV impulse response".to_owned(),
        format!(
            "{} ch · {} Hz · {}-bit {sample}",
            spec.channels, spec.sample_rate, spec.bits_per_sample
        ),
        format!("{frames} frames ({seconds:.2} s)"),
    ])
}

fn preview_graphic_eq(text: &str) -> Option<Vec<String>> {
    let s = graphic_eq_summary(text)?;
    Some(vec![
        "GraphicEQ target curve".to_owned(),
        format!(
            "{} points  {}–{}",
            s.points,
            format::freq_compact(s.min_hz),
            format::freq_compact(s.max_hz)
        ),
        format!(
            "gain {} … {}",
            format::signed(s.min_gain, 1),
            format::gain(s.max_gain)
        ),
        String::new(),
        "Fitted to parametric bands".to_owned(),
        "(shelves + peaks) on import.".to_owned(),
    ])
}

fn preview_preset(preset: &resonance_preset::model::Preset) -> Vec<String> {
    let mut out = vec![
        if preset.name.is_empty() {
            "(unnamed)".to_owned()
        } else {
            preset.name.clone()
        },
        format!("preamp {}", format::gain(preset.preamp_db)),
        String::new(),
        "Effects".to_owned(),
    ];
    let fx = &preset.effects;
    for (label, id, effect) in [
        ("Fidelity", FxEffectId::Fidelity, &fx.fidelity),
        ("Ambience", FxEffectId::Ambience, &fx.ambience),
        ("Surround", FxEffectId::Surround, &fx.surround),
        ("DynBoost", FxEffectId::DynamicBoost, &fx.dynamic_boost),
        ("Bass", FxEffectId::Bass, &fx.bass),
    ] {
        let mark = if effect.enabled { "on " } else { "off" };
        out.push(format!(
            " {mark} {label:<9} {:>5}",
            format::effect_amount(id, effect.intensity)
        ));
    }
    out.push(String::new());
    push_bands(&mut out, &preset_bands(preset));
    out
}

fn push_bands(out: &mut Vec<String>, bands: &[BandState]) {
    out.push(format!("EQ bands: {}", bands.len()));
    out.extend(bands.iter().take(PREVIEW_BANDS).map(|b| {
        format!(
            " {:2} {:>7} {:>5} dB Q{:.2}",
            b.band_type.abbrev(),
            format::freq_compact(b.freq),
            format::signed(b.gain_db, 1),
            b.q
        )
    }));
    if bands.len() > PREVIEW_BANDS {
        out.push(format!(" … (+{} more)", bands.len() - PREVIEW_BANDS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;

    struct Rig {
        dir: tempfile::TempDir,
        jobs: Receiver<FsJob>,
        dialog: FileDialog,
    }

    impl Rig {
        fn new(purpose: Purpose) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            fs::create_dir_all(root.join("Zeta")).unwrap();
            fs::create_dir_all(root.join("alpha")).unwrap();
            for f in ["b.fac", "A.TOML", "ir.WAV", "notes.md", ".hidden.toml"] {
                fs::write(root.join(f), "").unwrap();
            }
            fs::write(root.join("alpha").join("in.txt"), "Preamp: -3 dB\n").unwrap();
            let (tx, jobs) = mpsc::channel();
            let start = root.to_owned();
            let dialog = FileDialog::open_at(tx, purpose, "name".into(), start, Missing::UseParent);
            let mut rig = Self { dir, jobs, dialog };
            rig.settle();
            rig
        }

        /// Run queued jobs until none are left.
        fn settle(&mut self) -> Option<PathBuf> {
            let mut file = None;
            while let Ok(job) = self.jobs.try_recv() {
                file = self.dialog.apply(run_job(job)).or(file);
            }
            file
        }

        fn names(&self) -> Vec<&str> {
            let entries = self.dialog.browser.entries();
            entries.iter().map(|i| i.name.as_str()).collect()
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }
    }

    #[test]
    fn lists_parent_then_folders_then_matching_files() {
        let names = ["..", "alpha", "Zeta"];
        let listed = |purpose| Rig::new(purpose).names().join(" ");
        assert_eq!(
            listed(Purpose::LoadPreset),
            format!("{} A.TOML b.fac", names.join(" "))
        );
        assert_eq!(
            listed(Purpose::LoadIr),
            format!("{} ir.WAV", names.join(" "))
        );
        assert_eq!(
            listed(Purpose::Export(ExportSource::Live)),
            format!("{} A.TOML b.fac ir.WAV notes.md", names.join(" "))
        );
    }

    #[test]
    fn search_and_cursor_stay_inside_the_list() {
        let mut rig = Rig::new(Purpose::LoadPreset);
        rig.dialog.browser.move_cursor(-3);
        assert_eq!(rig.dialog.browser.cursor(), 0);
        rig.dialog.browser.move_cursor(99);
        assert_eq!(rig.dialog.browser.cursor(), 4);
        rig.dialog.browser.set_search("ALP");
        assert_eq!(rig.names(), ["..", "alpha"]);
        assert_eq!(rig.dialog.browser.cursor(), 1);
    }

    #[test]
    fn folders_open_files_are_returned_and_navigation_clears_the_search() {
        let mut rig = Rig::new(Purpose::LoadPreset);
        rig.dialog.browser.set_search("alp");
        assert_eq!(rig.dialog.browser.activate(1), None);
        assert!(rig.dialog.browser.is_loading());
        rig.settle();
        assert_eq!(rig.dialog.browser.search(), "");
        assert_eq!(rig.names(), ["..", "in.txt"]);
        let file = rig.path("alpha").join("in.txt");
        assert_eq!(rig.dialog.browser.activate(1), None);
        assert_eq!(rig.settle(), Some(file.clone()));
        assert_eq!(rig.dialog.browser.activate(1), Some(file.clone()));
        assert_eq!(rig.dialog.choice(), Choice::Load(file));
        assert!(rig.dialog.browser.preview()[1].contains("\u{2212}3.0 dB"));
        rig.dialog.browser.go_to_parent();
        rig.settle();
        assert_eq!(rig.dialog.browser.cwd(), rig.dir.path());
        assert_eq!(rig.dialog.choice(), Choice::Nothing);
    }

    #[test]
    fn outdated_answers_are_ignored() {
        let mut rig = Rig::new(Purpose::LoadPreset);
        let (alpha, zeta) = (rig.path("alpha"), rig.path("Zeta"));
        rig.dialog.browser.navigate(alpha);
        rig.dialog.browser.navigate(zeta.clone());
        let slow = run_job(rig.jobs.recv().unwrap());
        let latest = run_job(rig.jobs.recv().unwrap());
        rig.dialog.apply(latest);
        rig.dialog.apply(slow);
        assert_eq!(rig.dialog.browser.cwd(), zeta);
    }

    #[test]
    fn an_answer_for_a_closed_dialog_is_not_for_the_next() {
        let mut closed = Rig::new(Purpose::LoadPreset);
        let mut rig = Rig::new(Purpose::LoadPreset);
        let typed = closed.path("b.fac").display().to_string();
        closed.dialog.browser.go_to_typed(&typed);
        rig.dialog.browser.navigate(rig.path("alpha"));
        let late = run_job(closed.jobs.recv().unwrap());
        assert_eq!(rig.dialog.apply(late), None);
        rig.settle();
        assert_eq!(rig.dialog.browser.cwd(), rig.path("alpha"));
    }

    #[test]
    fn nothing_is_exported_into_a_folder_that_is_still_being_read() {
        let mut rig = Rig::new(Purpose::Export(ExportSource::Live));
        fs::write(rig.path("alpha").join("name.toml"), "").unwrap();
        rig.dialog.browser.navigate(rig.path("alpha"));
        assert_eq!(rig.dialog.choice(), Choice::Nothing);
        rig.settle();
        let taken = rig.path("alpha").join("name.toml");
        assert_eq!(rig.dialog.choice(), Choice::Overwrite(taken));
    }

    #[test]
    fn a_file_that_cannot_be_read_cannot_be_loaded() {
        let mut rig = Rig::new(Purpose::LoadIr);
        rig.dialog.browser.move_cursor(3);
        assert!(matches!(rig.dialog.choice(), Choice::Load(_)));
        rig.settle();
        assert!(rig.dialog.browser.preview()[0].starts_with("Cannot read WAV"));
        assert_eq!(rig.dialog.choice(), Choice::Nothing);
        // Curve files are not looked at, so they are not refused here either.
        let mut curves = Rig::new(Purpose::LoadMeasurement);
        curves.dialog.browser.move_cursor(4);
        curves.settle();
        assert_eq!(curves.dialog.choice(), Choice::Load(curves.path("b.fac")));
    }

    #[test]
    fn typed_paths_open_folders_pick_files_and_report_nonsense() {
        let mut rig = Rig::new(Purpose::LoadPreset);
        let cwd = rig.dir.path().to_owned();
        rig.dialog.browser.go_to_typed("/no/such/place");
        assert_eq!(rig.settle(), None);
        assert!(rig.dialog.browser.error().is_some());
        assert_eq!(rig.dialog.browser.cwd(), cwd);
        let file = rig.path("A.TOML");
        rig.dialog.browser.go_to_typed(&file.display().to_string());
        assert_eq!(rig.settle(), Some(file));
        let alpha = rig.path("alpha");
        let typed = format!(" {} ", alpha.display());
        rig.dialog.browser.go_to_typed(&typed);
        rig.settle();
        assert_eq!(rig.dialog.browser.cwd(), alpha);
        assert!(rig.dialog.browser.error().is_none());
    }

    #[test]
    fn a_typed_file_of_the_wrong_type_is_refused_in_the_dialog() {
        for (purpose, file, kinds) in [
            (Purpose::LoadIr, "b.fac", ".wav"),
            (Purpose::LoadPreset, "ir.WAV", ".fac, .txt, .toml"),
        ] {
            let mut rig = Rig::new(purpose);
            let typed = rig.path(file).display().to_string();
            rig.dialog.browser.go_to_typed(&typed);
            assert_eq!(rig.settle(), None);
            let problem = format!("Wrong type of file: this dialog loads {kinds} files");
            assert_eq!(rig.dialog.browser.error(), Some(problem.as_str()));
        }
        let mut rig = Rig::new(Purpose::ImportTarget);
        let file = rig.path("notes.md");
        rig.dialog.browser.go_to_typed(&file.display().to_string());
        assert_eq!(rig.settle(), Some(file));
    }

    #[test]
    fn missing_start_folders_fall_back_or_are_created() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a").join("b");
        assert_eq!(first_existing_dir(&deep), dir.path());
        let event = run_job(FsJob::List {
            ticket: 1,
            dir: deep.clone(),
            missing: Missing::Create,
            filter: Filter::Everything,
        });
        assert!(matches!(event.body, FsBody::Listed(l) if l.dir == deep));
    }

    #[test]
    fn export_names_are_cleaned_and_existing_files_flagged() {
        let mut rig = Rig::new(Purpose::Export(ExportSource::Live));
        assert_eq!(rig.dialog.choice(), Choice::Save(rig.path("name.toml")));
        rig.dialog.filename = "x/y.toml".into();
        assert_eq!(rig.dialog.choice(), Choice::Save(rig.path("x_y.toml")));
        rig.dialog.filename = " ".into();
        assert_eq!(rig.dialog.choice(), Choice::Nothing);
        fs::write(rig.path("taken.toml"), "").unwrap();
        let typed = rig.path("taken.toml").display().to_string();
        rig.dialog.browser.go_to_typed(&typed);
        assert_eq!(rig.settle(), None);
        assert_eq!(rig.dialog.filename, "taken");
        assert_eq!(
            rig.dialog.choice(),
            Choice::Overwrite(rig.path("taken.toml"))
        );

        let mut apo = Rig::new(Purpose::Export(ExportSource::Apo));
        apo.dialog.filename = "eq.txt".into();
        assert_eq!(apo.dialog.choice(), Choice::Save(apo.path("eq.txt")));
    }

    #[test]
    fn only_a_file_that_sets_something_is_a_preset() {
        let dir = tempfile::tempdir().unwrap();
        let problem = |name: &str, text: &str| {
            let path = dir.path().join(name);
            fs::write(&path, text).unwrap();
            read_preview(&path).problem
        };
        for text in [
            "",
            "hello\n",
            "frequency dB\n20.0 90.52\n",
            "Preamp: 0 dB\n",
        ] {
            assert_eq!(
                problem("a.txt", text).as_deref(),
                Some("Not a preset: no bands, preamp or effects in a.txt"),
                "{text}"
            );
        }
        for text in [
            "Preamp: -3 dB\n",
            "Filter 1: ON PK Fc 60 Hz Gain 5 dB Q 1.0\n",
            "Convolution: ir.wav\n",
            "GraphicEQ: 20 -1; 20000 4\n",
        ] {
            assert_eq!(problem("a.txt", text), None, "{text}");
        }
        // A flat profile of ours is a choice, not a mistake.
        assert_eq!(problem("flat.toml", "preamp_db = 0.0\nbands = []\n"), None);
        for (name, text) in [("a.fac", "x"), ("a.toml", "preamp_db = ["), ("a.wav", "x")] {
            assert!(problem(name, text).is_some(), "{name}");
        }
    }

    #[test]
    fn previews_describe_each_kind_of_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.path().join(name);
            fs::write(&path, text).unwrap();
            read_preview(&path).lines
        };
        let band = "[[bands]]\nfreq = 1000.0\ngain_db = 3.0\nq = 1.41\n";
        let toml = file("p.TOML", &band.repeat(18));
        assert_eq!(toml[0], "Resonance profile");
        assert_eq!(toml[3], "EQ bands: 18");
        assert_eq!(toml[4], " PK  1.0kHz  +3.0 dB Q1.41");
        assert_eq!(toml.last().unwrap(), " … (+2 more)");
        let curve = read_preview(&dir.path().join("p.TOML")).curve;
        assert_eq!(curve.len(), PREVIEW_CURVE_POINTS);
        assert!(curve.iter().any(|(_, db)| *db > 50.0));
        let graphic = file("g.txt", "GraphicEQ: 20 -1; 20000 4\n");
        assert_eq!(graphic[1], "2 points  20Hz–20.0kHz");
        assert_eq!(graphic[2], "gain \u{2212}1.0 … +4.0 dB");
        assert!(file("bad.wav", "x")[0].starts_with("Cannot read WAV"));
        assert_eq!(
            read_preview(&dir.path().join("none.txt")).lines[0],
            "Cannot read file"
        );

        let wav = dir.path().join("ir.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(&wav, spec).unwrap();
        for _ in 0..480 {
            writer.write_sample(0.0_f32).unwrap();
        }
        writer.finalize().unwrap();
        assert_eq!(
            read_preview(&wav).lines,
            [
                "WAV impulse response",
                "1 ch · 48000 Hz · 32-bit float",
                "480 frames (0.01 s)"
            ]
        );
    }
}
