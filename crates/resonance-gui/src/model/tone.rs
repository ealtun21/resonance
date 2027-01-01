//! Simple mode: eight named tone sliders, each backed by one EQ band, and the A/B listening test
//! that sets them.

use crate::curve::Response;
use resonance_ipc::{
    BandScope, BandState, BandType, ChannelMask, Command, DaemonState, EffectsState, FxEffectId,
};
use std::fmt;
use std::hash::{BuildHasher, Hasher};

/// Largest boost or cut of a tone slider.
pub(crate) const TONE_LIMIT_DB: f64 = 8.0;

const FREQ_TOLERANCE_HZ: f64 = 0.5;
const Q_TOLERANCE: f64 = 0.005;
const SAME_DB: f64 = 1e-9;
/// A peak this far above full scale is a rounding error and no reason to turn the preamp down.
const PEAK_TOLERANCE_DB: f64 = 0.01;

// ── Slots and values ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ToneSlot {
    Rumble,
    Bass,
    Warmth,
    Voice,
    Presence,
    Clarity,
    Sparkle,
    Air,
}

impl ToneSlot {
    pub(crate) const ALL: [Self; 8] = [
        Self::Rumble,
        Self::Bass,
        Self::Warmth,
        Self::Voice,
        Self::Presence,
        Self::Clarity,
        Self::Sparkle,
        Self::Air,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Rumble => "Rumble",
            Self::Bass => "Bass",
            Self::Warmth => "Warmth",
            Self::Voice => "Voice",
            Self::Presence => "Presence",
            Self::Clarity => "Clarity",
            Self::Sparkle => "Sparkle",
            Self::Air => "Air",
        }
    }

    pub(crate) const fn freq(self) -> f64 {
        match self {
            Self::Rumble => 60.0,
            Self::Bass => 150.0,
            Self::Warmth => 400.0,
            Self::Voice => 1000.0,
            Self::Presence => 2400.0,
            Self::Clarity => 6000.0,
            Self::Sparkle => 12_000.0,
            Self::Air => 16_000.0,
        }
    }

    const fn band_type(self) -> BandType {
        match self {
            Self::Rumble => BandType::LowShelf,
            Self::Air => BandType::HighShelf,
            Self::Bass
            | Self::Warmth
            | Self::Voice
            | Self::Presence
            | Self::Clarity
            | Self::Sparkle => BandType::Peaking,
        }
    }

    const fn q(self) -> f64 {
        match self.band_type() {
            BandType::LowShelf | BandType::HighShelf => 0.70,
            _ => 0.90,
        }
    }

    pub(super) const fn band(self, gain_db: f64) -> BandState {
        BandState {
            band_type: self.band_type(),
            freq: self.freq(),
            gain_db,
            q: self.q(),
            enabled: true,
            channels: ChannelMask::ALL,
            slope_db_oct: resonance_ipc::default_slope_db_oct(),
            scope: BandScope::Stereo,
            dynamics: None,
        }
    }

    fn owns(self, band: &BandState) -> bool {
        band.band_type == self.band_type()
            && (band.freq - self.freq()).abs() <= FREQ_TOLERANCE_HZ
            && (band.q - self.q()).abs() <= Q_TOLERANCE
            && band.channels == ChannelMask::ALL
            && band.scope == BandScope::Stereo
            && band.dynamics.is_none()
            // The slope changes a shelf's shape, so a steep one is the user's own.
            && (!band.band_type.uses_slope()
                || band.slope_db_oct == resonance_ipc::default_slope_db_oct())
    }

    /// The slot a band belongs to, or `None` for the user's own bands.
    pub(crate) fn of(band: &BandState) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.owns(band))
    }
}

/// The eight slider values in dB, in [`ToneSlot::ALL`] order.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct ToneValues([f64; 8]);

impl ToneValues {
    /// Read the values from a band list. A slot without an enabled band is 0.
    pub(crate) fn read(bands: &[BandState]) -> Self {
        let mut values = Self::default();
        for band in bands.iter().filter(|b| b.enabled) {
            if let Some(slot) = ToneSlot::of(band) {
                // Two bands in one slot are the same filter twice, so their gains add up.
                values.set(slot, values.get(slot) + band.gain_db);
            }
        }
        values
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "`ToneSlot` has eight variants numbered 0 to 7 and the array has eight entries"
    )]
    pub(crate) const fn get(&self, slot: ToneSlot) -> f64 {
        self.0[slot as usize]
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "`ToneSlot` has eight variants numbered 0 to 7 and the array has eight entries"
    )]
    const fn set(&mut self, slot: ToneSlot, db: f64) {
        self.0[slot as usize] = db;
    }

    fn matches(&self, other: &Self) -> bool {
        self.0
            .iter()
            .zip(&other.0)
            .all(|(a, b)| (a - b).abs() < SAME_DB)
    }

    /// `bands` with the tone bands changed to these values. Everything else keeps its place.
    fn write(&self, bands: &[BandState]) -> Vec<BandState> {
        let current = Self::read(bands);
        ToneSlot::ALL
            .into_iter()
            .fold(bands.to_vec(), |bands, slot| {
                let value = self.get(slot);
                if value.abs() >= SAME_DB && (value - current.get(slot)).abs() < SAME_DB {
                    bands
                } else {
                    write_slot(bands, slot, value)
                }
            })
    }
}

fn write_slot(mut bands: Vec<BandState>, slot: ToneSlot, value: f64) -> Vec<BandState> {
    let keep = if value.abs() < SAME_DB {
        None
    } else {
        bands
            .iter()
            .position(|b| b.enabled && slot.owns(b))
            .or_else(|| bands.iter().position(|b| slot.owns(b)))
            .or_else(|| {
                bands.push(slot.band(value));
                Some(bands.len() - 1)
            })
    };
    if let Some(band) = keep.and_then(|i| bands.get_mut(i)) {
        band.gain_db = value;
        band.enabled = true;
    }
    bands
        .into_iter()
        .enumerate()
        .filter(|(i, b)| Some(*i) == keep || !(b.enabled && slot.owns(b)))
        .map(|(_, b)| b)
        .collect()
}

// ── Headroom ───────────────────────────────────────────────────────────────

/// The Bass effect is one band, as `resonance-dsp` builds it: its place, its width and the gain
/// at full strength.
const BASS_HZ: f64 = 90.0;
const BASS_Q: f64 = 2.5;
const BASS_FULL_DB: f64 = 15.0;

/// The Surround effect, as `resonance-dsp` computes it: how much of the slider counts, and how
/// much of that goes onto the sides and comes off the middle.
const SURROUND_SCALE: f64 = 0.7;
const SURROUND_SIDE: f64 = 3.0;
const SURROUND_MID: f64 = 0.3;

/// `preamp_db`, or as much less (in 0.1 dB steps) as keeps the loudest point of the sound at
/// full scale. Never more than `preamp_db`.
pub(crate) fn clear_of_clipping(
    preamp_db: f64,
    bands: &[BandState],
    effects: &EffectsState,
    sample_rate: f64,
    channels: usize,
) -> f64 {
    under_peak(preamp_db, peak_db(bands, effects, sample_rate, channels))
}

/// `preamp_db`, or as much less (in 0.1 dB steps) as keeps a gain of `peak_db` at full scale.
pub(crate) fn under_peak(preamp_db: f64, peak_db: f64) -> f64 {
    if preamp_db + peak_db <= PEAK_TOLERANCE_DB {
        preamp_db
    } else {
        // `+ 0.0` turns a negative zero into a plain one.
        -((peak_db - PEAK_TOLERANCE_DB) * 10.0).ceil() / 10.0 + 0.0
    }
}

/// The most gain in dB a steady tone gets from `bands` and the Surround and Bass effects behind
/// them, anywhere from 0 Hz to half the sample rate. With the preamp this far below zero, they
/// turn no tone that fits into one that clips.
// shortcut: band dynamics and the effects of `unpredictable` are left out; count dynamics in
// when they are heard to clip.
pub(crate) fn peak_db(
    bands: &[BandState],
    effects: &EffectsState,
    sample_rate: f64,
    channels: usize,
) -> f64 {
    let bass = bass_boost(effects);
    let wide = surround_db(effects, channels);
    let everywhere = bands.iter().all(|band| band.channels == ChannelMask::ALL);
    let channels = if everywhere { 1 } else { channels.max(1) };
    // A cut in the middle does not make room for what is only at the sides.
    let scopes = match wide {
        None if bands.iter().all(|band| band.scope == BandScope::Stereo) => {
            vec![(BandScope::Stereo, 0.0)]
        }
        None => vec![(BandScope::Mid, 0.0), (BandScope::Side, 0.0)],
        Some((mid_db, side_db)) => vec![(BandScope::Mid, mid_db), (BandScope::Side, side_db)],
    };
    (0..channels)
        .flat_map(|channel| scopes.iter().map(move |&scope| (channel, scope)))
        .map(|(channel, (scope, after_db))| {
            let heard: Vec<_> = bands
                .iter()
                .filter(|band| band.scope == BandScope::Stereo || band.scope == scope)
                .chain(&bass)
                .cloned()
                .collect();
            Response::of_channel(&heard, channel, sample_rate).peak_db() + after_db
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

/// What the Surround effect does to the middle and to the sides, in dB, while it is at work:
/// on two channels only. The louder of the two is the most it adds to any signal that fits.
fn surround_db(effects: &EffectsState, channels: usize) -> Option<(f64, f64)> {
    let (intensity, enabled) = effects.get(FxEffectId::Surround);
    (enabled && intensity != 0.0 && channels == 2).then(|| {
        let scaled = intensity * SURROUND_SCALE;
        let db = |gain: f64| 20.0 * gain.log10();
        (
            db(1.0 - SURROUND_MID * scaled),
            db((1.0 + SURROUND_SIDE * scaled).max(0.0)),
        )
    })
}

/// The Bass effect as the band it is, while it makes anything louder. A cut makes no room:
/// the effects before it may have held the level down already.
fn bass_boost(effects: &EffectsState) -> Option<BandState> {
    let (intensity, enabled) = effects.get(FxEffectId::Bass);
    (enabled && intensity > 0.0).then(|| BandState {
        freq: BASS_HZ,
        q: BASS_Q,
        ..ToneSlot::Bass.band(intensity * BASS_FULL_DB)
    })
}

/// The effects that are on and can clip whatever the preamp is: `peak_db` cannot tell what
/// they add. Fidelity adds overtones and Ambience an echo to the full signal; Dynamic Boost
/// holds the level just under full scale itself, and a Bass boost comes after it.
pub(crate) fn unpredictable(effects: &EffectsState) -> impl Iterator<Item = FxEffectId> {
    let on = |effect| {
        let (intensity, enabled) = effects.get(effect);
        enabled && intensity != 0.0
    };
    let boosted = bass_boost(effects).is_some();
    [
        (FxEffectId::Fidelity, true),
        (FxEffectId::Ambience, true),
        (FxEffectId::DynamicBoost, boosted),
    ]
    .into_iter()
    .filter(move |&(effect, counts)| counts && on(effect))
    .map(|(effect, _)| effect)
}

// ── Slider edits ───────────────────────────────────────────────────────────

/// Which of the slider's two buttons was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Up,
    Down,
}

/// The next whole dB above or below `value`, within the slider's range. From a value beyond the
/// range, set in Advanced mode, a step only leads back.
pub(crate) fn stepped(value: f64, step: Step) -> f64 {
    let next = match step {
        Step::Up => (value + SAME_DB).floor() + 1.0,
        Step::Down => (value - SAME_DB).ceil() - 1.0,
    };
    within_reach(next, value)
}

/// `next` within the slider's range, which stretches as far as the value it replaces.
fn within_reach(next: f64, current: f64) -> f64 {
    next.clamp(current.min(-TONE_LIMIT_DB), current.max(TONE_LIMIT_DB))
}

/// `value` on the 0.5 dB grid sliders use, within the slider's range.
pub(crate) fn snapped(value: f64) -> f64 {
    // `+ 0.0` turns a negative zero into a plain one.
    to_half_db(value).clamp(-TONE_LIMIT_DB, TONE_LIMIT_DB) + 0.0
}

fn to_half_db(value: f64) -> f64 {
    (value * 2.0).round() / 2.0
}

/// Where a slider edit stands. A drag sends `Live` edits and one final `Commit`; a button press
/// or key is a `Commit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditPhase {
    /// Never removes a band, so its index stays valid while state echoes lag behind the pointer.
    Live,
    /// A slider at 0 gives its band back.
    Commit,
}

/// The command that sets one slider (`value_db` is snapped to 0.5 dB and kept within reach), or
/// `None` when nothing changes. Adding and removing a band go through `ApplyState`, so an edit computed from
/// a slightly stale state cannot add the band twice or remove a neighbour.
pub(crate) fn set_slot(
    state: &DaemonState,
    slot: ToneSlot,
    value_db: f64,
    phase: EditPhase,
) -> Option<Command> {
    if !value_db.is_finite() {
        return None;
    }
    let current = ToneValues::read(&state.bands).get(slot);
    let value = within_reach(to_half_db(value_db), current) + 0.0;
    let is_zero = value.abs() < SAME_DB;
    let mut owned = state
        .bands
        .iter()
        .enumerate()
        .filter(|(_, b)| b.enabled && slot.owns(b));
    match (owned.next(), owned.next()) {
        (None, _) if is_zero => None,
        (Some((index, band)), None) if !is_zero || phase == EditPhase::Live => {
            ((band.gain_db - value).abs() >= SAME_DB).then(|| Command::SetBand {
                index,
                freq: slot.freq(),
                gain_db: value,
                q: slot.q(),
            })
        }
        _ => Some(apply(state, write_slot(state.bands.clone(), slot, value))),
    }
}

fn apply(state: &DaemonState, bands: Vec<BandState>) -> Command {
    Command::ApplyState {
        preamp_db: state.preamp_db,
        enabled: state.enabled,
        bands,
        effects: state.effects.clone(),
    }
}

// ── Starting points ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartingPoint {
    Flat,
    Warm,
    Bright,
    BassBoost,
}

impl StartingPoint {
    pub(crate) const ALL: [Self; 4] = [Self::Flat, Self::Warm, Self::Bright, Self::BassBoost];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Warm => "Warm",
            Self::Bright => "Bright",
            Self::BassBoost => "Bass boost",
        }
    }

    pub(crate) const fn values(self) -> ToneValues {
        ToneValues(match self {
            Self::Flat => [0.0; 8],
            Self::Warm => [3.0, 2.0, 1.0, 0.0, -1.0, -1.0, 0.0, 1.0],
            Self::Bright => [-1.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 2.0],
            Self::BassBoost => [5.0, 4.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0],
        })
    }

    /// The starting point the current values match exactly.
    pub(crate) fn matching(values: &ToneValues) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.values().matches(values))
    }

    /// Set all eight sliders at once: one command, one undo step.
    pub(crate) fn command(self, state: &DaemonState) -> Command {
        let bands = self.values().write(&state.bands);
        Command::ApplyState {
            preamp_db: clear_of_clipping(
                state.preamp_db,
                &bands,
                &state.effects,
                state.sample_rate,
                state.channels,
            ),
            enabled: state.enabled,
            bands,
            effects: state.effects.clone(),
        }
    }
}

// ── Listening test ─────────────────────────────────────────────────────────

/// What one round of the listening test varies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Bass,
    Treble,
    Warmth,
    Presence,
}

impl Dimension {
    const ROUNDS: [Self; 4] = [Self::Bass, Self::Treble, Self::Warmth, Self::Presence];
    /// Low to high frequency, for the summary.
    const SPOKEN: [Self; 4] = [Self::Bass, Self::Warmth, Self::Presence, Self::Treble];

    const fn slots(self) -> &'static [ToneSlot] {
        match self {
            Self::Bass => &[ToneSlot::Rumble, ToneSlot::Bass],
            Self::Treble => &[ToneSlot::Sparkle, ToneSlot::Air],
            Self::Warmth => &[ToneSlot::Warmth],
            Self::Presence => &[ToneSlot::Presence, ToneSlot::Clarity],
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Bass => "bass",
            Self::Treble => "treble",
            Self::Warmth => "warmth",
            Self::Presence => "presence",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    A,
    B,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    PreferA,
    PreferB,
    SoundTheSame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestProgress {
    /// Asking about round `round` (from 1) of `total`.
    Round {
        round: usize,
        total: usize,
    },
    Finished,
}

/// What the test found: a lead sentence part and the changes, so the UI can stress the changes.
/// `Display` gives the whole sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestSummary {
    pub(crate) lead: &'static str,
    /// Empty when nothing changed.
    pub(crate) changes: Vec<String>,
}

impl fmt::Display for TestSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.lead)?;
        if !self.changes.is_empty() {
            write!(f, ": {}", self.changes.join(", "))?;
        }
        f.write_str(".")
    }
}

/// The part of the daemon state the test changes and restores.
#[derive(Debug, Clone)]
struct ChainSnapshot {
    preamp_db: f64,
    enabled: bool,
    bands: Vec<BandState>,
    effects: EffectsState,
}

impl ChainSnapshot {
    fn of(state: &DaemonState) -> Self {
        Self {
            preamp_db: state.preamp_db,
            enabled: state.enabled,
            bands: state.bands.clone(),
            effects: state.effects.clone(),
        }
    }

    fn command(&self, bands: Vec<BandState>, preamp_db: f64) -> Command {
        Command::ApplyState {
            preamp_db,
            enabled: self.enabled,
            bands,
            effects: self.effects.clone(),
        }
    }
}

/// Eight A/B rounds over the tone sliders. Nothing here is sent: the caller plays a variant by
/// sending [`ListeningTest::variant_state`] without an undo step, and ends with exactly one of
/// [`apply`](Self::apply) (one undo step, back to the state before the test) or
/// [`discard`](Self::discard) (no undo step).
#[derive(Debug, Clone)]
pub(crate) struct ListeningTest {
    before: ChainSnapshot,
    sample_rate: f64,
    channels: usize,
    start: ToneValues,
    values: ToneValues,
    round: usize,
    /// The variant that has the dimension raised this round. Never shown.
    raised: Variant,
    rng: SplitMix64,
}

impl ListeningTest {
    pub(crate) const ROUNDS: usize = 2 * Dimension::ROUNDS.len();
    const FIRST_STEP_DB: f64 = 3.0;
    const SECOND_STEP_DB: f64 = 1.5;

    pub(crate) fn start(state: &DaemonState) -> Self {
        let seed = std::hash::RandomState::new().build_hasher().finish();
        Self::with_seed(state, seed)
    }

    pub(crate) fn with_seed(state: &DaemonState, seed: u64) -> Self {
        Self::begin(
            ChainSnapshot::of(state),
            state.sample_rate,
            state.channels,
            SplitMix64(seed),
        )
    }

    /// Start over from the state before this test.
    #[must_use]
    pub(crate) fn redo(self) -> Self {
        Self::begin(self.before, self.sample_rate, self.channels, self.rng)
    }

    /// Carry the answers over to a chain that was edited meanwhile: the sliders they moved keep
    /// what was found, the others follow the chain.
    pub(crate) fn rebase(&mut self, state: &DaemonState) {
        self.before = ChainSnapshot::of(state);
        self.sample_rate = state.sample_rate;
        self.channels = state.channels;
        let now = ToneValues::read(&state.bands);
        for slot in ToneSlot::ALL {
            if (self.values.get(slot) - self.start.get(slot)).abs() < SAME_DB {
                self.values.set(slot, now.get(slot));
                self.start.set(slot, now.get(slot));
            }
        }
    }

    fn begin(
        before: ChainSnapshot,
        sample_rate: f64,
        channels: usize,
        mut rng: SplitMix64,
    ) -> Self {
        let start = ToneValues::read(&before.bands);
        Self {
            before,
            sample_rate,
            channels,
            start,
            values: start,
            round: 0,
            raised: rng.variant(),
            rng,
        }
    }

    pub(crate) const fn progress(&self) -> TestProgress {
        if self.round < Self::ROUNDS {
            TestProgress::Round {
                round: self.round + 1,
                total: Self::ROUNDS,
            }
        } else {
            TestProgress::Finished
        }
    }

    /// The dimension and step in dB of the current round; `None` when finished.
    fn question(&self) -> Option<(Dimension, f64)> {
        let first_pass = self.round < Dimension::ROUNDS.len();
        let dimension = Dimension::ROUNDS
            .into_iter()
            .cycle()
            .nth(self.round)
            .filter(|_| self.round < Self::ROUNDS)?;
        Some((
            dimension,
            if first_pass {
                Self::FIRST_STEP_DB
            } else {
                Self::SECOND_STEP_DB
            },
        ))
    }

    fn variant_values(&self, variant: Variant) -> ToneValues {
        let mut values = self.values;
        if let Some((dimension, step)) = self.question() {
            let step = if variant == self.raised { step } else { -step };
            for &slot in dimension.slots() {
                let from = values.get(slot).clamp(-TONE_LIMIT_DB, TONE_LIMIT_DB);
                values.set(slot, (from + step).clamp(-TONE_LIMIT_DB, TONE_LIMIT_DB));
            }
        }
        values
    }

    /// The whole chain with this variant's tone. Once finished, both variants are the result.
    ///
    /// For the UI to say: "A and B play equally loud, so you compare the tone and not the volume."
    /// Both variants of every round start from [`Self::shared_preamp`]; the louder one is turned
    /// down from there to the quieter one, in 0.1 dB steps.
    pub(crate) fn variant_state(&self, variant: Variant) -> Command {
        let other = match variant {
            Variant::A => Variant::B,
            Variant::B => Variant::A,
        };
        let bands = self.bands_with(&self.variant_values(variant));
        if self.progress() == TestProgress::Finished {
            return self.keep(bands);
        }
        let other = self.bands_with(&self.variant_values(other));
        let excess = self.loudness(&bands) - self.loudness(&other);
        let attenuation = (excess.max(0.0) * 10.0).round() / 10.0;
        self.before
            .command(bands, self.shared_preamp() - attenuation)
    }

    /// One preamp for the whole test, low enough for the loudest tone its answers can lead to.
    pub(crate) fn shared_preamp(&self) -> f64 {
        let mut loudest = self.start;
        for &slot in Dimension::ROUNDS.iter().flat_map(|d| d.slots()) {
            let start = self.start.get(slot);
            let raised = start.max(-TONE_LIMIT_DB) + Self::FIRST_STEP_DB + Self::SECOND_STEP_DB;
            loudest.set(slot, raised.min(TONE_LIMIT_DB).max(start));
        }
        self.fitting_preamp(&self.bands_with(&loudest))
    }

    fn fitting_preamp(&self, bands: &[BandState]) -> f64 {
        clear_of_clipping(
            self.before.preamp_db,
            bands,
            &self.before.effects,
            self.sample_rate,
            self.channels,
        )
    }

    fn keep(&self, bands: Vec<BandState>) -> Command {
        let preamp_db = self.fitting_preamp(&bands);
        self.before.command(bands, preamp_db)
    }

    fn loudness(&self, bands: &[BandState]) -> f64 {
        Response::of(bands, self.sample_rate).loudness_db()
    }

    /// Answer the current round and move on. Does nothing once finished.
    pub(crate) fn choose(&mut self, choice: Choice) {
        if self.round >= Self::ROUNDS {
            return;
        }
        match choice {
            Choice::PreferA => self.values = self.variant_values(Variant::A),
            Choice::PreferB => self.values = self.variant_values(Variant::B),
            Choice::SoundTheSame => {}
        }
        self.round += 1;
        self.raised = self.rng.variant();
    }

    /// The tone found so far. Sliders the answers moved are rounded to 0.5 dB, the rest are left
    /// exactly as they were.
    pub(crate) fn result(&self) -> ToneValues {
        let mut result = self.values;
        for slot in ToneSlot::ALL {
            if (self.values.get(slot) - self.start.get(slot)).abs() >= SAME_DB {
                result.set(slot, snapped(self.values.get(slot)));
            }
        }
        result
    }

    /// Plain-language description of what the answers changed.
    pub(crate) fn summary(&self) -> TestSummary {
        let result = self.result();
        let change = |dimension: Dimension| {
            dimension
                .slots()
                .iter()
                .map(|&slot| result.get(slot) - self.start.get(slot))
                .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                .unwrap_or(0.0)
        };
        let changes: Vec<_> = Dimension::SPOKEN
            .into_iter()
            .filter_map(|d| describe_change(change(d), d.label()))
            .collect();
        let tilt = change(Dimension::Bass) + change(Dimension::Warmth)
            - change(Dimension::Presence)
            - change(Dimension::Treble);
        let lead = if changes.is_empty() {
            "You liked the sound best the way it was"
        } else if tilt >= SAME_DB {
            "You leaned warm"
        } else if tilt <= -SAME_DB {
            "You leaned bright"
        } else {
            "You kept the balance between warm and bright"
        };
        TestSummary { lead, changes }
    }

    /// Keep the result, with the preamp from before the test unless that would clip.
    pub(crate) fn apply(&self) -> Command {
        self.keep(self.bands_with(&self.result()))
    }

    fn bands_with(&self, values: &ToneValues) -> Vec<BandState> {
        values.write(&self.before.bands)
    }
}

fn describe_change(db: f64, name: &str) -> Option<String> {
    let size = db.abs();
    if size < SAME_DB {
        return None;
    }
    Some(match (size < 2.0, db > 0.0) {
        (true, true) => format!("a touch more {name}"),
        (true, false) => format!("a touch less {name}"),
        (false, true) => format!("+{size} dB {name}"),
        (false, false) => format!("\u{2212}{size} dB {name}"),
    })
}

/// Small seedable generator: the test needs eight coin flips, not a crate.
#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    const fn variant(&mut self) -> Variant {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        if (z ^ (z >> 31)) & 1 == 0 {
            Variant::A
        } else {
            Variant::B
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::ViewRange;
    use resonance_ipc::{BandDynamics, Meters};

    fn state(bands: Vec<BandState>) -> DaemonState {
        DaemonState {
            enabled: true,
            preamp_db: -4.25,
            eq_enabled: true,
            bands,
            effects: EffectsState {
                bass_intensity: 0.4,
                bass_enabled: true,
                ..EffectsState::default()
            },
            current_preset: None,
            sample_rate: 48_000.0,
            capture_rate: 48_000.0,
            channels: 2,
            out_channels: 2,
            channel_layout: vec!["FL".into(), "FR".into()],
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

    fn own_band(freq: f64, gain_db: f64) -> BandState {
        BandState {
            freq,
            q: 1.41,
            ..ToneSlot::Voice.band(gain_db)
        }
    }

    /// What the daemon does with the commands used here.
    fn run(state: &mut DaemonState, cmd: Command) {
        match cmd {
            Command::ApplyState {
                preamp_db,
                enabled,
                bands,
                effects,
            } => {
                state.preamp_db = preamp_db;
                state.enabled = enabled;
                state.bands = bands;
                state.effects = effects;
            }
            Command::SetBand {
                index,
                freq,
                gain_db,
                q,
            } => {
                let b = &mut state.bands[index];
                (b.freq, b.gain_db, b.q) = (freq, gain_db, q);
            }
            other => panic!("unexpected command {other:?}"),
        }
    }

    fn set(state: &mut DaemonState, slot: ToneSlot, db: f64, phase: EditPhase) {
        if let Some(cmd) = set_slot(state, slot, db, phase) {
            run(state, cmd);
        }
    }

    fn values(state: &DaemonState) -> [f64; 8] {
        ToneValues::read(&state.bands).0
    }

    fn assert_values(actual: [f64; 8], expected: [f64; 8]) {
        assert!(
            ToneValues(actual).matches(&ToneValues(expected)),
            "{actual:?} != {expected:?}"
        );
    }

    #[test]
    fn every_slot_recognises_its_own_band() {
        for slot in ToneSlot::ALL {
            assert_eq!(ToneSlot::of(&slot.band(3.0)), Some(slot));
        }
        let within = BandState {
            freq: 1000.4,
            q: 0.904,
            ..ToneSlot::Voice.band(1.0)
        };
        assert_eq!(ToneSlot::of(&within), Some(ToneSlot::Voice));
    }

    #[test]
    fn near_misses_stay_the_users_own() {
        let voice = || ToneSlot::Voice.band(3.0);
        let misses = [
            BandState {
                freq: 1000.6,
                ..voice()
            },
            BandState {
                q: 0.906,
                ..voice()
            },
            BandState {
                band_type: BandType::Notch,
                ..voice()
            },
            BandState {
                channels: ChannelMask::single(0),
                ..voice()
            },
            BandState {
                scope: BandScope::Mid,
                ..voice()
            },
            BandState {
                dynamics: Some(BandDynamics::DEFAULT),
                ..voice()
            },
            BandState {
                slope_db_oct: 24,
                ..ToneSlot::Air.band(3.0)
            },
            BandState {
                band_type: BandType::HighShelf,
                ..ToneSlot::Rumble.band(3.0)
            },
        ];
        for band in misses {
            assert_eq!(ToneSlot::of(&band), None, "{band:?}");
        }
    }

    #[test]
    fn slot_round_trip_adds_edits_and_removes() {
        let own = vec![own_band(1000.0, 5.0), own_band(80.0, -3.0)];
        let mut s = state(own.clone());
        set(&mut s, ToneSlot::Bass, 2.0, EditPhase::Commit);
        assert_eq!(s.bands.len(), 3);
        assert_eq!(s.bands[2], ToneSlot::Bass.band(2.0));

        let edit = set_slot(&s, ToneSlot::Bass, 3.3, EditPhase::Commit).unwrap();
        assert!(
            matches!(edit, Command::SetBand { index: 2, gain_db, .. } if (gain_db - 3.5).abs() < 1e-9)
        );
        run(&mut s, edit);
        assert!((ToneValues::read(&s.bands).get(ToneSlot::Bass) - 3.5).abs() < 1e-9);

        set(&mut s, ToneSlot::Bass, 0.0, EditPhase::Commit);
        assert_eq!(s.bands, own);
        assert_eq!(s.effects, state(Vec::new()).effects);
    }

    #[test]
    fn nothing_is_sent_when_nothing_changes() {
        let mut s = state(vec![ToneSlot::Air.band(2.0)]);
        assert!(set_slot(&s, ToneSlot::Air, 2.0, EditPhase::Live).is_none());
        assert!(set_slot(&s, ToneSlot::Air, f64::NAN, EditPhase::Commit).is_none());
        assert!(set_slot(&s, ToneSlot::Bass, 0.2, EditPhase::Commit).is_none());
        set(&mut s, ToneSlot::Air, 99.0, EditPhase::Commit);
        assert_values(values(&s), [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 8.0]);
    }

    #[test]
    fn a_drag_through_zero_keeps_the_band_until_release() {
        let mut s = state(vec![ToneSlot::Voice.band(1.0), own_band(500.0, 4.0)]);
        set(&mut s, ToneSlot::Voice, 0.0, EditPhase::Live);
        assert_eq!(s.bands.len(), 2);
        set(&mut s, ToneSlot::Voice, 0.0, EditPhase::Commit);
        assert_eq!(s.bands, [own_band(500.0, 4.0)]);
    }

    #[test]
    fn edits_from_a_stale_state_do_no_harm() {
        let stale = state(vec![own_band(500.0, 4.0)]);
        let mut s = stale.clone();
        for db in [1.0, 2.0] {
            run(
                &mut s,
                set_slot(&stale, ToneSlot::Bass, db, EditPhase::Live).unwrap(),
            );
        }
        assert_eq!(s.bands, [own_band(500.0, 4.0), ToneSlot::Bass.band(2.0)]);

        let stale = state(vec![ToneSlot::Bass.band(2.0), own_band(500.0, 4.0)]);
        let mut s = stale.clone();
        for _ in 0..2 {
            run(
                &mut s,
                set_slot(&stale, ToneSlot::Bass, 0.0, EditPhase::Commit).unwrap(),
            );
        }
        assert_eq!(s.bands, [own_band(500.0, 4.0)]);
    }

    #[test]
    fn duplicates_add_up_and_collapse_on_edit() {
        let mut s = state(vec![
            ToneSlot::Bass.band(2.0),
            own_band(90.0, 1.0),
            ToneSlot::Bass.band(1.0),
        ]);
        assert!((ToneValues::read(&s.bands).get(ToneSlot::Bass) - 3.0).abs() < 1e-9);
        set(&mut s, ToneSlot::Bass, 4.0, EditPhase::Live);
        assert_eq!(s.bands, [ToneSlot::Bass.band(4.0), own_band(90.0, 1.0)]);
    }

    #[test]
    fn a_disabled_tone_band_reads_zero_and_is_reused() {
        let off = BandState {
            enabled: false,
            ..ToneSlot::Bass.band(5.0)
        };
        let mut s = state(vec![off.clone()]);
        assert_values(values(&s), [0.0; 8]);
        assert!(set_slot(&s, ToneSlot::Bass, 0.0, EditPhase::Commit).is_none());
        set(&mut s, ToneSlot::Bass, 1.0, EditPhase::Commit);
        assert_eq!(s.bands, [ToneSlot::Bass.band(1.0)]);
    }

    #[test]
    fn a_band_set_beyond_the_slider_steps_from_where_it_is() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
        near(stepped(12.5, Step::Down), 12.0);
        near(stepped(12.5, Step::Up), 12.5);
        near(stepped(-12.5, Step::Up), -12.0);
        near(stepped(-12.5, Step::Down), -12.5);

        let mut s = state(vec![ToneSlot::Rumble.band(12.5)]);
        set(&mut s, ToneSlot::Rumble, 12.0, EditPhase::Commit);
        near(values(&s)[0], 12.0);
        // It only comes back: never further out than it was.
        set(&mut s, ToneSlot::Rumble, 14.0, EditPhase::Commit);
        near(values(&s)[0], 12.0);
        set(&mut s, ToneSlot::Rumble, -9.0, EditPhase::Commit);
        near(values(&s)[0], -8.0);
    }

    #[test]
    fn buttons_step_whole_db_and_drags_snap_to_half() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} != {b}");
        near(stepped(0.0, Step::Up), 1.0);
        near(stepped(2.5, Step::Up), 3.0);
        near(stepped(2.5, Step::Down), 2.0);
        near(stepped(-3.0, Step::Down), -4.0);
        near(stepped(8.0, Step::Up), 8.0);
        near(stepped(-8.0, Step::Down), -8.0);
        near(snapped(1.3), 1.5);
        near(snapped(-40.0), -8.0);
        assert!(snapped(-0.1).is_sign_positive());
    }

    #[test]
    fn starting_points_apply_exactly_and_keep_own_bands() {
        let own = own_band(3000.0, -6.0);
        let mut s = state(vec![ToneSlot::Voice.band(7.0), own.clone()]);
        assert_eq!(StartingPoint::matching(&ToneValues::read(&s.bands)), None);
        for point in StartingPoint::ALL {
            let cmd = point.command(&s);
            run(&mut s, cmd);
            assert_values(values(&s), point.values().0);
            assert_eq!(
                StartingPoint::matching(&ToneValues::read(&s.bands)),
                Some(point)
            );
            assert_eq!(s.bands.iter().filter(|b| **b == own).count(), 1);
        }
        let cmd = StartingPoint::Flat.command(&s);
        run(&mut s, cmd);
        assert_eq!(s.bands, [own]);
    }

    /// Bands of a variant, after checking that only tone bands differ from the snapshot.
    fn variant(test: &ListeningTest, own: &[BandState], variant: Variant) -> [f64; 8] {
        let mut s = state(Vec::new());
        run(&mut s, test.variant_state(variant));
        let rest: Vec<_> = s
            .bands
            .iter()
            .filter(|b| ToneSlot::of(b).is_none())
            .cloned()
            .collect();
        assert_eq!(rest, own);
        assert!(s.preamp_db <= -4.25);
        values(&s)
    }

    #[test]
    fn full_test_flow_with_a_fixed_seed() {
        let own = vec![own_band(1000.0, 5.0), own_band(9000.0, -3.0)];
        let mut bands = own.clone();
        bands.insert(1, ToneSlot::Bass.band(1.0));
        let before = state(bands);
        let mut test = ListeningTest::with_seed(&before, 7);

        // Slot indices each round varies, and its step.
        let rounds: [(&[usize], f64); 8] = [
            (&[0, 1], 3.0),
            (&[6, 7], 3.0),
            (&[2], 3.0),
            (&[4, 5], 3.0),
            (&[0, 1], 1.5),
            (&[6, 7], 1.5),
            (&[2], 1.5),
            (&[4, 5], 1.5),
        ];
        let mut expected = [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut raised_as = Vec::new();
        for (n, (slots, step)) in rounds.into_iter().enumerate() {
            assert_eq!(
                test.progress(),
                TestProgress::Round {
                    round: n + 1,
                    total: 8
                }
            );
            let shifted = |by: f64| {
                let mut v = expected;
                for &i in slots {
                    v[i] += by;
                }
                v
            };
            let a = variant(&test, &own, Variant::A);
            let b = variant(&test, &own, Variant::B);
            let a_is_up = a[slots[0]] > b[slots[0]];
            raised_as.push(a_is_up);
            let (up, down) = if a_is_up { (a, b) } else { (b, a) };
            assert_values(up, shifted(step));
            assert_values(down, shifted(-step));
            // Always more bass, never more treble, no opinion on the rest.
            let choice = match n {
                0 | 4 if a_is_up => Choice::PreferA,
                0 | 4 => Choice::PreferB,
                5 if a_is_up => Choice::PreferB,
                5 => Choice::PreferA,
                _ => Choice::SoundTheSame,
            };
            expected = match n {
                0 | 4 => shifted(step),
                5 => shifted(-step),
                _ => expected,
            };
            test.choose(choice);
        }
        assert!(raised_as.contains(&true) && raised_as.contains(&false));
        assert_eq!(test.progress(), TestProgress::Finished);
        test.choose(Choice::PreferA);
        assert_values(test.result().0, expected);
        assert_values(variant(&test, &own, Variant::A), expected);
        assert_eq!(
            test.summary().to_string(),
            "You leaned warm: +4.5 dB bass, a touch less treble."
        );

        let mut s = before.clone();
        run(&mut s, test.apply());
        assert_values(values(&s), expected);
        assert!(s.preamp_db < before.preamp_db && fits(&s));
        assert_eq!(s.effects, before.effects);

        let again = test.redo();
        assert_eq!(again.progress(), TestProgress::Round { round: 1, total: 8 });
        assert_values(again.result().0, values(&before));
    }

    #[test]
    fn variants_play_equally_loud_without_raising_the_preamp() {
        let before = state(vec![own_band(200.0, 6.0), ToneSlot::Bass.band(1.0)]);
        let mut test = ListeningTest::with_seed(&before, 5);
        let shared = test.shared_preamp();
        assert!(shared < before.preamp_db);
        for round in 0..ListeningTest::ROUNDS {
            let [(preamp_a, level_a), (preamp_b, level_b)] = [Variant::A, Variant::B].map(|v| {
                let mut s = before.clone();
                run(&mut s, test.variant_state(v));
                let level = Response::of(&s.bands, s.sample_rate).loudness_db();
                (s.preamp_db, level)
            });
            if round == 0 {
                assert!((level_a - level_b).abs() > 1.0, "bass is clearly louder");
            }
            assert!((preamp_b - preamp_a - (level_a - level_b)).abs() <= 0.1);
            // The quieter one plays at the preamp all rounds share, the louder one below it.
            assert!((preamp_a.max(preamp_b) - shared).abs() < 1e-12);
            test.choose(Choice::PreferA);
        }
        let kept = clear_of_clipping(
            before.preamp_db,
            &test.bands_with(&test.result()),
            &before.effects,
            before.sample_rate,
            before.channels,
        );
        for cmd in [test.variant_state(Variant::A), test.apply()] {
            let mut s = before.clone();
            s.preamp_db = -20.0;
            run(&mut s, cmd);
            assert!((s.preamp_db - kept).abs() < 1e-12);
        }
    }

    /// Whether the loudest point stays at or below full scale, measured on a finer grid than
    /// the rule uses.
    fn fits(s: &DaemonState) -> bool {
        let heard: Vec<_> = s
            .bands
            .iter()
            .cloned()
            .chain(bass_boost(&s.effects))
            .collect();
        (0..s.channels).all(|channel| {
            Response::of_channel(&heard, channel, s.sample_rate)
                .trace(ViewRange::FULL, 3000)
                .into_iter()
                .all(|(_, db)| db + s.preamp_db <= 0.02)
        })
    }

    /// The rule with every effect off.
    fn clear(preamp_db: f64, bands: &[BandState], sample_rate: f64) -> f64 {
        clear_of_clipping(preamp_db, bands, &EffectsState::default(), sample_rate, 2)
    }

    #[test]
    fn the_preamp_goes_down_to_the_peak_and_never_up() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
        let voice = [ToneSlot::Voice.band(3.0)];
        near(clear(0.0, &voice, 48_000.0), -3.0);
        near(clear(-3.0, &voice, 48_000.0), -3.0);
        near(clear(-9.0, &voice, 48_000.0), -9.0);
        let cut = [ToneSlot::Voice.band(-3.0)];
        near(clear(0.0, &cut, 48_000.0), 0.0);
        near(clear(4.0, &[], 48_000.0), 0.0);
        // Bands on different channels do not add up, wherever the louder one is.
        let on = |channel, gain_db| BandState {
            channels: ChannelMask::single(channel),
            ..own_band(1000.0, gain_db)
        };
        let apart = [on(0, 3.0), on(1, 5.0)];
        near(clear(0.0, &apart, 48_000.0), -5.0);
        // Neither do bands on the middle and the sides.
        let mid_cut = BandState {
            scope: BandScope::Mid,
            ..own_band(1000.0, -3.0)
        };
        let scoped = [own_band(1000.0, 4.0), mid_cut];
        near(clear(0.0, &scoped, 48_000.0), -4.0);
    }

    #[test]
    fn the_room_reaches_beyond_the_graph() {
        // A treble shelf goes on rising above 20 kHz, and a bass shelf below 20 Hz.
        let air = [ToneSlot::Air.band(6.0)];
        let rumble = [BandState {
            freq: 30.0,
            ..ToneSlot::Rumble.band(6.0)
        }];
        for rate in [48_000.0, 96_000.0] {
            let top = Response::of(&air, rate).db_at(rate / 2.0);
            assert!(top - Response::of(&air, rate).db_at(20_000.0) > 0.2);
            assert!(clear(0.0, &air, rate) + top <= PEAK_TOLERANCE_DB);
            let bottom = Response::of(&rumble, rate).db_at(0.0);
            assert!(bottom - Response::of(&rumble, rate).db_at(20.0) > 0.2);
            assert!(clear(0.0, &rumble, rate) + bottom <= PEAK_TOLERANCE_DB);
        }
    }

    /// How much louder in dB the real effect makes a tone, once it has settled.
    fn measured_db(effect: &mut dyn resonance_dsp::effects::Effect, hz: f64, side: f64) -> f64 {
        const RATE: f64 = 48_000.0;
        const LEVEL: f64 = 0.05;
        let mut samples: Vec<f64> = (0..48_000)
            .flat_map(|i| {
                let tone = LEVEL * (std::f64::consts::TAU * hz * f64::from(i) / RATE).sin();
                [tone, tone * side]
            })
            .collect();
        effect.process(&mut samples, 2);
        let settled = samples.iter().skip(48_000);
        let peak = settled.fold(0.0_f64, |peak, sample| peak.max(sample.abs()));
        20.0 * (peak / LEVEL).log10()
    }

    fn with_bass(intensity: f64) -> EffectsState {
        EffectsState {
            bass_intensity: intensity,
            bass_enabled: true,
            ..EffectsState::default()
        }
    }

    #[test]
    fn the_bass_effect_counts_as_much_as_it_plays() {
        use resonance_dsp::effects::{BassBoostEffect, Effect};
        for intensity in [0.25, 0.7, 1.0] {
            let mut bass = BassBoostEffect::new(2, 48_000.0);
            bass.set_intensity(intensity);
            let played = measured_db(&mut bass, BASS_HZ, 1.0);
            let counted = peak_db(&[], &with_bass(intensity), 48_000.0, 2);
            assert!((played - counted).abs() < 0.02, "{played} is not {counted}");
            let preamp = clear_of_clipping(0.0, &[], &with_bass(intensity), 48_000.0, 2);
            assert!(preamp + played <= 0.02 && preamp + played > -0.12);
        }
        // On top of a band at the same place, the two add up.
        let band = [own_band(BASS_HZ, 4.0)];
        let both = peak_db(&band, &with_bass(1.0), 48_000.0, 2);
        assert!((both - 19.0).abs() < 0.01, "{both}");
        // A cut makes no room, and neither does an effect that is off.
        assert!((peak_db(&band, &with_bass(-1.0), 48_000.0, 2) - 4.0).abs() < 0.01);
        let off = EffectsState {
            bass_enabled: false,
            ..with_bass(1.0)
        };
        assert!((peak_db(&band, &off, 48_000.0, 2) - 4.0).abs() < 0.01);
    }

    #[test]
    fn the_surround_effect_counts_as_much_as_it_plays() {
        use resonance_dsp::effects::{Effect, SurroundEffect};
        let with_surround = |intensity| EffectsState {
            surround_intensity: intensity,
            surround_enabled: true,
            ..EffectsState::default()
        };
        for intensity in [-1.0, -0.3, 0.4, 1.0] {
            let mut surround = SurroundEffect::new(48_000.0);
            surround.set_intensity(intensity);
            // The same on both channels is all middle; mirrored it is all sides.
            let middle = measured_db(&mut surround, 1000.0, 1.0);
            let sides = measured_db(&mut surround, 1000.0, -1.0);
            let counted = peak_db(&[], &with_surround(intensity), 48_000.0, 2);
            assert!((middle.max(sides) - counted).abs() < 0.02, "{intensity}");
        }
        // At full width the sides are nearly 10 dB up, and a cut in the middle makes no room.
        let widest = with_surround(1.0);
        assert!((peak_db(&[], &widest, 48_000.0, 2) - 9.83).abs() < 0.01);
        let mid_cut = BandState {
            scope: BandScope::Mid,
            ..own_band(1000.0, -6.0)
        };
        assert!((peak_db(&[mid_cut], &widest, 48_000.0, 2) - 9.83).abs() < 0.01);
        // It only works on two channels.
        assert!(peak_db(&[], &widest, 48_000.0, 6).abs() < 1e-9);
    }

    #[test]
    fn effects_with_a_level_nobody_can_tell_are_named() {
        let named = |effects: &EffectsState| unpredictable(effects).collect::<Vec<_>>();
        assert!(named(&with_bass(1.0)).is_empty());
        let all = EffectsState {
            fidelity_intensity: 0.5,
            fidelity_enabled: true,
            ambience_intensity: 0.5,
            ambience_enabled: true,
            dynamic_boost_intensity: 0.5,
            dynamic_boost_enabled: true,
            crossfeed_intensity: 0.5,
            crossfeed_enabled: true,
            ..EffectsState::default()
        };
        // Dynamic Boost holds the level itself: it only counts with a Bass boost behind it.
        assert_eq!(named(&all), [FxEffectId::Fidelity, FxEffectId::Ambience]);
        let boosted = EffectsState {
            bass_intensity: 0.5,
            bass_enabled: true,
            fidelity_enabled: false,
            ambience_intensity: 0.0,
            ..all
        };
        assert_eq!(named(&boosted), [FxEffectId::DynamicBoost]);
    }

    #[test]
    fn starting_points_do_not_clip() {
        for point in StartingPoint::ALL {
            let mut s = state(vec![own_band(100.0, 4.0)]);
            s.preamp_db = 0.0;
            let cmd = point.command(&s);
            run(&mut s, cmd);
            assert!(fits(&s) && s.preamp_db <= -3.9, "{point:?}");
        }
    }

    #[test]
    fn no_answers_make_the_test_clip() {
        for seed in 0..12 {
            let mut before = state(vec![own_band(4700.0, 6.0), ToneSlot::Bass.band(6.0)]);
            before.preamp_db = -6.0;
            let mut test = ListeningTest::with_seed(&before, seed);
            let shared = test.shared_preamp();
            for round in 0..=ListeningTest::ROUNDS {
                for variant in [Variant::A, Variant::B] {
                    let mut s = before.clone();
                    run(&mut s, test.variant_state(variant));
                    assert!(fits(&s), "seed {seed}, round {round}");
                }
                assert!((test.shared_preamp() - shared).abs() < 1e-12);
                // Always the raised one: the loudest way through the test.
                test.choose(match test.raised {
                    Variant::A => Choice::PreferA,
                    Variant::B => Choice::PreferB,
                });
            }
            let mut s = before.clone();
            run(&mut s, test.apply());
            assert!(fits(&s) && s.preamp_db < before.preamp_db);
        }
    }

    #[test]
    fn a_seed_repeats_and_seeds_differ() {
        let s = state(Vec::new());
        let order = |seed| {
            let mut t = ListeningTest::with_seed(&s, seed);
            (0..8)
                .map(|_| {
                    let raised = t.raised;
                    t.choose(Choice::SoundTheSame);
                    raised
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(order(1), order(1));
        assert!((2..20).any(|seed| order(seed) != order(1)));
    }

    #[test]
    fn no_opinion_changes_nothing() {
        // 12 dB and 1.2 dB are values only the advanced page can set.
        let before = state(vec![ToneSlot::Bass.band(12.0), ToneSlot::Air.band(1.2)]);
        let mut test = ListeningTest::start(&before);
        for _ in 0..8 {
            test.choose(Choice::SoundTheSame);
        }
        let mut s = before.clone();
        run(&mut s, test.apply());
        assert_eq!(s.bands, before.bands);
        assert_eq!(
            test.summary().to_string(),
            "You liked the sound best the way it was."
        );
    }

    #[test]
    fn variants_stay_within_the_slider_range() {
        let before = state(vec![ToneSlot::Rumble.band(7.0), ToneSlot::Bass.band(-7.0)]);
        let test = ListeningTest::with_seed(&before, 3);
        let mut seen = [
            variant(&test, &[], Variant::A),
            variant(&test, &[], Variant::B),
        ];
        seen.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_values(seen[0], [4.0, -8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_values(seen[1], [8.0, -4.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn summary_leads_follow_the_numbers() {
        let mut test = ListeningTest::with_seed(&state(Vec::new()), 1);
        test.values.set(ToneSlot::Clarity, 3.0);
        test.values.set(ToneSlot::Warmth, -1.5);
        assert_eq!(
            test.summary().to_string(),
            "You leaned bright: a touch less warmth, +3 dB presence."
        );
        test.values = ToneValues::default();
        test.values.set(ToneSlot::Air, -3.0);
        test.values.set(ToneSlot::Bass, -3.0);
        assert_eq!(
            test.summary().to_string(),
            "You kept the balance between warm and bright: \u{2212}3 dB bass, \u{2212}3 dB treble."
        );
    }
}
