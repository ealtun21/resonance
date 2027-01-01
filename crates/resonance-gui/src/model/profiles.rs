//! Read-only view of the daemon's saved profile files, for previews and the
//! list of changes since the last save.

use super::prefs::UiMode;
use super::reference::file_name;
use super::tone::{ToneSlot, ToneValues};
use super::undo::Snapshot;
use super::{format, labels};
use resonance_ipc::{
    BandState, BandType, ChannelMask, ConvolutionState, DaemonState, EffectsState, FxEffectId,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Real profiles are a few KiB; anything past this is not one.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Profile name cleaned by the daemon's own rule (`sanitize_name` in its
/// `config.rs`), so comparing it with the saved list matches what a save will do.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ProfileName(String);

/// Longest name whose file, with `.toml` after it, a file system takes.
const MAX_NAME_BYTES: usize = 255 - ".toml".len();

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum NameError {
    #[error("Enter a profile name")]
    Empty,
    #[error(
        "This name is too long: the limit is {} characters, fewer with accented or non-Latin \
         letters",
        MAX_NAME_BYTES
    )]
    TooLong,
}

impl ProfileName {
    pub(crate) fn parse(raw: &str) -> Result<Self, NameError> {
        let clean = |s: &str| {
            s.trim()
                .replace(['/', '\\'], "_")
                .trim_matches('.')
                .to_owned()
        };
        let mut name = clean(raw);
        // The daemon cleans once more on its side, so settle on a name that no longer changes.
        loop {
            let next = clean(&name);
            if next == name {
                break;
            }
            name = next;
        }
        if name.is_empty() {
            Err(NameError::Empty)
        } else if name.len() > MAX_NAME_BYTES {
            Err(NameError::TooLong)
        } else {
            Ok(Self(name))
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether saving under this name writes over the file of `existing`.
    pub(crate) fn same_file(&self, existing: &str) -> bool {
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            self.0.to_lowercase() == existing.to_lowercase()
        } else {
            self.0 == existing
        }
    }
}

impl std::fmt::Display for ProfileName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Minimum,
    Linear,
}

impl Phase {
    pub(crate) const fn from_linear(linear: bool) -> Self {
        if linear { Self::Linear } else { Self::Minimum }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Minimum => "min phase",
            Self::Linear => "linear phase",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct IrRef {
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) enabled: bool,
}

impl From<&ConvolutionState> for IrRef {
    fn from(c: &ConvolutionState) -> Self {
        Self {
            path: c.path.clone(),
            enabled: c.enabled,
        }
    }
}

/// What a saved profile (or the live chain) contains.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProfileSummary {
    pub(crate) preamp_db: f64,
    pub(crate) enabled: bool,
    pub(crate) bands: Vec<BandState>,
    pub(crate) effects: EffectsState,
    pub(crate) phase: Phase,
    pub(crate) convolution: Option<IrRef>,
    pub(crate) dither_bits: Option<u32>,
}

impl ProfileSummary {
    pub(crate) const fn band_count(&self) -> usize {
        self.bands.len()
    }
}

impl From<&DaemonState> for ProfileSummary {
    fn from(s: &DaemonState) -> Self {
        Self {
            preamp_db: s.preamp_db,
            enabled: s.enabled,
            bands: s.bands.clone(),
            effects: s.effects.clone(),
            phase: Phase::from_linear(s.phase_mode_linear),
            convolution: s.convolution.as_ref().map(IrRef::from),
            dither_bits: s.dither_bits,
        }
    }
}

impl From<Snapshot> for ProfileSummary {
    fn from(s: Snapshot) -> Self {
        Self {
            preamp_db: s.preamp_db,
            enabled: s.enabled,
            bands: s.bands,
            effects: s.effects,
            phase: s.phase,
            convolution: s.convolution,
            dither_bits: s.dither_bits,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ProfileError {
    #[error("reading {}", file_name(path))]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} is too large for a profile", file_name(path))]
    TooLarge { path: PathBuf },
    #[error("parsing {}", file_name(path))]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("building defaults")]
    Defaults(#[from] toml::ser::Error),
}

/// Lenient mirror of the daemon's `Profile`: any field may be missing.
#[derive(Deserialize)]
#[serde(default)]
struct ProfileFile {
    preamp_db: f64,
    enabled: bool,
    effects: toml::Table,
    bands: Vec<toml::Table>,
    dither_bits: Option<u32>,
    convolution: Option<IrRef>,
    phase_mode: bool,
}

impl Default for ProfileFile {
    fn default() -> Self {
        Self {
            preamp_db: 0.0,
            enabled: true,
            effects: toml::Table::new(),
            bands: Vec::new(),
            dither_bits: None,
            convolution: None,
            phase_mode: false,
        }
    }
}

pub(crate) fn read_profile(path: &Path) -> Result<ProfileSummary, ProfileError> {
    let read_error = |source| ProfileError::Read {
        path: path.to_owned(),
        source,
    };
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(read_error)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(read_error)?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(ProfileError::TooLarge {
            path: path.to_owned(),
        });
    }
    let parse_error = |source| ProfileError::Parse {
        path: path.to_owned(),
        source,
    };
    let file: ProfileFile = toml::from_str(&text).map_err(parse_error)?;
    let effects_base = toml::Table::try_from(EffectsState::default())?;
    let band_base = toml::Table::try_from(default_band())?;
    Ok(ProfileSummary {
        preamp_db: file.preamp_db,
        enabled: file.enabled,
        effects: over_defaults(effects_base, file.effects).map_err(parse_error)?,
        bands: file
            .bands
            .into_iter()
            .map(|band| over_defaults(band_base.clone(), band).map_err(parse_error))
            .collect::<Result<_, _>>()?,
        phase: Phase::from_linear(file.phase_mode),
        convolution: file.convolution,
        dither_bits: file.dither_bits,
    })
}

pub(super) const fn default_band() -> BandState {
    BandState {
        band_type: BandType::Peaking,
        freq: 1000.0,
        gain_db: 0.0,
        q: 1.0,
        enabled: true,
        channels: ChannelMask::ALL,
        slope_db_oct: 12,
        scope: resonance_ipc::BandScope::Stereo,
        dynamics: None,
    }
}

fn over_defaults<T: DeserializeOwned + Serialize>(
    mut base: toml::Table,
    given: toml::Table,
) -> Result<T, toml::de::Error> {
    base.extend(given);
    base.try_into()
}

/// What the profile list can show for one saved file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SavedProfile {
    Ready(ProfileSummary),
    Unreadable { reason: String },
}

struct Cached {
    stamp: Option<(SystemTime, u64)>,
    profile: SavedProfile,
}

/// Saved profiles cached by modification time. Owned by the IPC worker thread:
/// one `stat` per profile each second never touches the UI thread.
pub(crate) struct ProfileReader {
    dir: PathBuf,
    cache: HashMap<String, Cached>,
}

impl ProfileReader {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            cache: HashMap::new(),
        }
    }

    /// Bring the cache in line with `names`; returns the new content when it changed.
    pub(crate) fn refresh(&mut self, names: &[String]) -> Option<HashMap<String, SavedProfile>> {
        let before = self.cache.len();
        self.cache.retain(|name, _| names.contains(name));
        let mut changed = self.cache.len() != before;
        for name in names {
            // Not `with_extension`: names may contain dots.
            let path = self.dir.join(format!("{name}.toml"));
            let stamp = std::fs::metadata(&path)
                .and_then(|m| Ok((m.modified()?, m.len())))
                .ok();
            if self.cache.get(name).is_some_and(|c| c.stamp == stamp) {
                continue;
            }
            let profile = read_profile(&path).map_or_else(
                |e| SavedProfile::Unreadable {
                    reason: with_causes(&e),
                },
                SavedProfile::Ready,
            );
            self.cache.insert(name.clone(), Cached { stamp, profile });
            changed = true;
        }
        changed.then(|| {
            self.cache
                .iter()
                .map(|(name, c)| (name.clone(), c.profile.clone()))
                .collect()
        })
    }
}

/// Error text with its source chain, for showing to the user.
pub(crate) fn with_causes(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(e) = cause {
        text.push_str(": ");
        text.push_str(&e.to_string());
        cause = e.source();
    }
    text
}

/// One line of "since last save".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Change {
    Edited {
        label: String,
        from: String,
        to: String,
    },
    Added {
        label: String,
        value: String,
    },
    Removed {
        label: String,
        value: String,
    },
}

/// Differences between the saved profile and the live chain. Values that look the
/// same at display precision are not listed. Simple mode knows no bands: it gets the tone
/// sliders by name, and one line for all other bands.
pub(crate) fn diff(saved: &ProfileSummary, live: &DaemonState, mode: UiMode) -> Vec<Change> {
    let layout = &live.channel_layout;
    let channels = live.channels;
    let live = ProfileSummary::from(live);
    let mut out = Changes(Vec::new());

    out.edited("Power", on_off(saved.enabled), on_off(live.enabled));
    out.edited(
        "Preamp",
        format::gain(saved.preamp_db),
        format::gain(live.preamp_db),
    );
    match mode {
        UiMode::Simple => diff_tuning(&saved.bands, &live.bands, layout, channels, &mut out),
        UiMode::Advanced => diff_bands(&saved.bands, &live.bands, layout, channels, &mut out),
    }
    for id in FxEffectId::ALL {
        out.edited(
            id.label(),
            effect_text(id, saved.effects.get(id)),
            effect_text(id, live.effects.get(id)),
        );
    }
    out.edited("EQ phase", saved.phase.label(), live.phase.label());
    out.edited(
        "Convolution",
        ir_text(saved.convolution.as_ref()),
        ir_text(live.convolution.as_ref()),
    );
    out.edited(
        "Dither",
        dither_text(saved.dither_bits),
        dither_text(live.dither_bits),
    );
    out.0
}

struct Changes(Vec<Change>);

impl Changes {
    fn edited(&mut self, label: impl Into<String>, from: impl Into<String>, to: impl Into<String>) {
        let (from, to) = (from.into(), to.into());
        if from != to {
            self.0.push(Change::Edited {
                label: label.into(),
                from,
                to,
            });
        }
    }
}

fn diff_tuning(
    saved: &[BandState],
    live: &[BandState],
    layout: &[String],
    channels: usize,
    out: &mut Changes,
) {
    let (from, to) = (ToneValues::read(saved), ToneValues::read(live));
    for slot in ToneSlot::ALL {
        out.edited(
            format!("{} tone", slot.label()),
            format::gain(from.get(slot)),
            format::gain(to.get(slot)),
        );
    }
    let others = |bands: &[BandState]| -> Vec<BandState> {
        bands
            .iter()
            .filter(|band| ToneSlot::of(band).is_none())
            .cloned()
            .collect()
    };
    let (saved, live) = (others(saved), others(live));
    let mut fine = Changes(Vec::new());
    diff_bands(&saved, &live, layout, channels, &mut fine);
    if !fine.0.is_empty() {
        let (from, to) = if saved.len() == live.len() {
            ("as saved".to_owned(), "changed".to_owned())
        } else {
            (
                labels::adjustments(saved.len()),
                labels::adjustments(live.len()),
            )
        };
        out.edited("Fine tuning", from, to);
    }
}

fn diff_bands(
    saved: &[BandState],
    live: &[BandState],
    layout: &[String],
    channels: usize,
    out: &mut Changes,
) {
    // shortcut: bands have no id, so equal bands at both ends are matched and the rest pair up in
    // order; use a real sequence diff if several edits in the middle read badly.
    let head = saved.iter().zip(live).take_while(|(a, b)| a == b).count();
    let saved_rest = saved.get(head..).unwrap_or_default();
    let live_rest = live.get(head..).unwrap_or_default();
    let tail = saved_rest
        .iter()
        .rev()
        .zip(live_rest.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let saved_mid = saved_rest
        .get(..saved_rest.len() - tail)
        .unwrap_or_default();
    let live_mid = live_rest.get(..live_rest.len() - tail).unwrap_or_default();

    for (i, (a, b)) in saved_mid.iter().zip(live_mid).enumerate() {
        diff_band(head + i + 1, a, b, layout, channels, out);
    }
    let paired = saved_mid.len().min(live_mid.len());
    for (i, band) in live_mid.iter().enumerate().skip(paired) {
        out.0.push(Change::Added {
            label: format!("Band {}", head + i + 1),
            value: band_text(band),
        });
    }
    for (i, band) in saved_mid.iter().enumerate().skip(paired) {
        out.0.push(Change::Removed {
            label: format!("Band {}", head + i + 1),
            value: band_text(band),
        });
    }
}

fn diff_band(
    number: usize,
    a: &BandState,
    b: &BandState,
    layout: &[String],
    channels: usize,
    out: &mut Changes,
) {
    let mut edited = |what: &str, from: String, to: String| {
        out.edited(format!("Band {number} {what}"), from, to);
    };
    edited(
        "enabled",
        on_off(a.enabled).to_owned(),
        on_off(b.enabled).to_owned(),
    );
    edited(
        "type",
        a.band_type.full().to_owned(),
        b.band_type.full().to_owned(),
    );
    edited("freq", format::freq(a.freq), format::freq(b.freq));
    edited("gain", format::gain(a.gain_db), format::gain(b.gain_db));
    edited("Q", format::q(a.q), format::q(b.q));
    edited("slope", slope_text(a), slope_text(b));
    edited(
        "scope",
        a.scope.full().to_owned(),
        b.scope.full().to_owned(),
    );
    edited(
        "channels",
        labels::channel_tag(a.channels, layout, channels),
        labels::channel_tag(b.channels, layout, channels),
    );
    edited("dynamics", dynamics_text(a), dynamics_text(b));
}

const fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn slope_text(band: &BandState) -> String {
    format!("{} dB/oct", band.slope_db_oct)
}

fn band_text(band: &BandState) -> String {
    format!(
        "{} {} {}",
        band.band_type.abbrev(),
        format::freq(band.freq),
        format::gain(band.gain_db)
    )
}

fn dynamics_text(band: &BandState) -> String {
    band.dynamics.map_or_else(
        || "off".to_owned(),
        |d| {
            format!(
                "{} above {}, {:.1}/{:.0} ms",
                format::gain(d.range_db),
                format::gain(d.threshold_db),
                d.attack_ms,
                d.release_ms
            )
        },
    )
}

fn effect_text(effect: FxEffectId, (intensity, enabled): (f64, bool)) -> String {
    let percent = format::effect_amount(effect, intensity);
    if enabled {
        percent
    } else {
        format!("{percent} (off)")
    }
}

fn ir_text(ir: Option<&IrRef>) -> String {
    ir.map_or_else(
        || "none".to_owned(),
        |ir| {
            let name = Path::new(&ir.path)
                .file_stem()
                .map_or_else(|| ir.path.clone(), |s| s.to_string_lossy().into_owned());
            if ir.enabled {
                name
            } else {
                format!("{name} (bypassed)")
            }
        },
    )
}

fn dither_text(bits: Option<u32>) -> String {
    bits.map_or_else(|| "off".to_owned(), |b| format!("{b}-bit"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo;

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::write(dir.join(format!("{name}.toml")), text).unwrap();
    }

    fn edited(label: &str, from: &str, to: &str) -> Change {
        Change::Edited {
            label: label.into(),
            from: from.into(),
            to: to.into(),
        }
    }

    #[test]
    fn names_are_cleaned_like_the_daemon_does() {
        let parse = |raw| ProfileName::parse(raw).map(|n| n.as_str().to_owned());
        assert_eq!(parse(" a/b "), Ok("a_b".into()));
        assert_eq!(parse("..\\x.."), Ok("_x".into()));
        assert_eq!(parse(". a ."), Ok("a".into()));
        assert_eq!(parse(" .. "), Err(NameError::Empty));
        assert!(ProfileName::parse("a/b").unwrap().same_file("a_b"));
    }

    #[test]
    fn missing_fields_default_and_unknown_ones_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "old",
            "preamp_db = -3\nfuture = 1\n[effects]\nbass_intensity = 0.5\nbass_enabled = true\n\
             loudness_enabled = true\n[[bands]]\nband_type = \"LowShelf\"\nfreq = 80\n",
        );
        let p = read_profile(&dir.path().join("old.toml")).unwrap();
        assert!((p.preamp_db + 3.0).abs() < 1e-9 && p.enabled);
        assert_eq!(p.effects.get(FxEffectId::Bass), (0.5, true));
        assert_eq!(p.band_count(), 1);
        assert_eq!(p.bands[0].band_type, BandType::LowShelf);
        assert_eq!(p.bands[0].slope_db_oct, 12);
        assert_eq!((p.phase, p.dither_bits), (Phase::Minimum, None));
    }

    #[test]
    fn reader_reloads_only_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "v1.5", "preamp_db = -1.0");
        write(dir.path(), "bad", "preamp_db = [");
        let mut reader = ProfileReader::new(dir.path().to_owned());
        let names = ["v1.5".to_owned(), "bad".to_owned()];
        let all = reader.refresh(&names).unwrap();
        assert!(matches!(&all["v1.5"], SavedProfile::Ready(p) if p.preamp_db < 0.0));
        assert!(matches!(&all["bad"], SavedProfile::Unreadable { reason } if !reason.is_empty()));
        assert_eq!(reader.refresh(&names), None);

        write(dir.path(), "v1.5", "preamp_db = -12.0");
        let all = reader.refresh(&names[..1]).unwrap();
        assert_eq!(all.len(), 1);
        assert!(matches!(&all["v1.5"], SavedProfile::Ready(p) if p.preamp_db < -11.0));
    }

    #[test]
    fn oversized_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "big", &"#".repeat(1024 * 1024 + 1));
        let result = read_profile(&dir.path().join("big.toml"));
        assert_eq!(
            result.unwrap_err().to_string(),
            "big.toml is too large for a profile"
        );
    }

    #[test]
    fn identical_chains_have_no_changes() {
        let live = demo::state();
        assert_eq!(
            diff(&ProfileSummary::from(&live), &live, UiMode::Advanced),
            []
        );
    }

    #[test]
    fn edits_are_labelled_with_old_and_new_values() {
        let mut live = demo::state();
        let saved = ProfileSummary::from(&live);
        live.preamp_db = -6.9;
        live.bands[0].gain_db = 4.7;
        live.bands[5].freq = 4100.0;
        live.bands[1].gain_db -= 0.001;
        live.effects.set(FxEffectId::Bass, 0.71, false);
        live.dither_bits = Some(16);
        assert_eq!(
            diff(&saved, &live, UiMode::Advanced),
            [
                edited("Preamp", "\u{2212}10.2 dB", "\u{2212}6.9 dB"),
                edited("Band 1 gain", "+4.5 dB", "+4.7 dB"),
                edited("Band 6 freq", "9.00 kHz", "4.10 kHz"),
                edited("Bass", "+71%", "+71% (off)"),
                edited("Dither", "off", "16-bit"),
            ]
        );
    }

    #[test]
    fn simple_mode_names_tones_and_sums_up_the_other_bands() {
        let mut live = demo::state();
        live.bands.push(ToneSlot::Clarity.band(1.5));
        let saved = ProfileSummary::from(&live);
        assert_eq!(diff(&saved, &live, UiMode::Simple), []);
        if let Some(clarity) = live.bands.last_mut() {
            clarity.gain_db = 3.0;
        }
        live.bands.push(ToneSlot::Bass.band(2.0));
        live.bands[0].gain_db = 4.7;
        let tones = [
            edited("Bass tone", "+0.0 dB", "+2.0 dB"),
            edited("Clarity tone", "+1.5 dB", "+3.0 dB"),
        ];
        let expected = |fine: Change| [tones.as_slice(), &[fine]].concat();
        assert_eq!(
            diff(&saved, &live, UiMode::Simple),
            expected(edited("Fine tuning", "as saved", "changed"))
        );
        let before = saved.band_count() - 1;
        live.bands.remove(2);
        assert_eq!(
            diff(&saved, &live, UiMode::Simple),
            expected(edited(
                "Fine tuning",
                &format!("{before} adjustments"),
                &format!("{} adjustments", before - 1),
            ))
        );
    }

    #[test]
    fn a_removed_middle_band_is_one_line() {
        let mut live = demo::state();
        let saved = ProfileSummary::from(&live);
        live.bands.remove(2);
        assert_eq!(
            diff(&saved, &live, UiMode::Advanced),
            [Change::Removed {
                label: "Band 3".into(),
                value: "PK 280 Hz \u{2212}7.4 dB".into()
            }]
        );
        let shorter = ProfileSummary::from(&live);
        assert!(matches!(
            diff(&shorter, &demo::state(), UiMode::Advanced).as_slice(),
            [Change::Added { label, .. }] if label == "Band 3"
        ));
    }
}
