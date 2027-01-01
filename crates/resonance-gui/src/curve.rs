//! Response and axis math for the frequency graph. Plots are described in unit coordinates
//! (0..1, y down); the drawing code maps them to pixels.

use resonance_dsp::filter::{ApoFilter, BiquadCoeffs};
use resonance_ipc::fr::{LOG_MAX, LOG_MIN};
use resonance_ipc::{BandState, BandType};
use std::time::Duration;

/// `(log10 Hz, dB)`.
pub(crate) type CurvePoint = (f64, f64);

pub(crate) const FREQ_MIN: f64 = 20.0;
pub(crate) const FREQ_MAX: f64 = 20_000.0;
/// Smallest half-range the dB axis shows.
pub(crate) const DB_RANGE: f64 = 18.0;
/// Largest half-range, and the value responses are clamped to.
pub(crate) const MAX_DB: f64 = 60.0;
/// Pointer distance within which a band node can be grabbed.
pub(crate) const PICK_RADIUS_PX: f64 = 14.0;

const DB_HEADROOM: f64 = 5.0;
const DB_SNAP: f64 = 0.05;
/// The old axis moved 20 % per 6.944 ms frame; this is the same glide as a time constant.
const DB_EASE_TAU: f64 = 0.0311;
const MIN_ZOOM_DECADES: f64 = 0.15;
const MIN_SELECT_DECADES: f64 = 0.05;
const ZOOM_PER_SCROLL_PX: f64 = 0.0015;
const SPECTRUM_ATTACK_TAU: f32 = 0.020;
const SPECTRUM_DECAY_TAU: f32 = 0.20;
const SPECTRUM_MAX_DT: f32 = 0.1;
/// Power ratio floor, so a notch centre stays finite (-240 dB).
const MIN_POWER: f64 = 1e-24;

/// Clamped log10 position of a frequency.
pub(crate) fn log_freq(hz: f64) -> f64 {
    hz.clamp(FREQ_MIN, FREQ_MAX).log10()
}

/// `n` evenly spaced positions from `lo` to `hi` inclusive (at least two).
pub(crate) fn log_grid(view: ViewRange, n: usize) -> impl Iterator<Item = f64> {
    let last = n.max(2) - 1;
    (0..=last).map(move |i| view.lo + view.span() * i as f64 / last as f64)
}

// ── Frequency window ───────────────────────────────────────────────────────

/// The visible frequency window in log10 Hz, always inside 20 Hz to 20 kHz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ViewRange {
    lo: f64,
    hi: f64,
}

impl Default for ViewRange {
    fn default() -> Self {
        Self::FULL
    }
}

impl ViewRange {
    pub(crate) const FULL: Self = Self {
        lo: LOG_MIN,
        hi: LOG_MAX,
    };

    pub(crate) const fn lo(self) -> f64 {
        self.lo
    }

    pub(crate) const fn hi(self) -> f64 {
        self.hi
    }

    pub(crate) fn span(self) -> f64 {
        self.hi - self.lo
    }

    pub(crate) fn is_zoomed(self) -> bool {
        self.lo > LOG_MIN + 1e-6 || self.hi < LOG_MAX - 1e-6
    }

    /// Window edges in Hz, for the zoom readout.
    pub(crate) fn hz(self) -> (f64, f64) {
        (10f64.powf(self.lo), 10f64.powf(self.hi))
    }

    /// Zoom around `center` (log10 Hz), which stays in place. Positive scroll zooms in.
    #[must_use]
    pub(crate) fn zoomed_at(self, center: f64, scroll_px: f64) -> Self {
        if !center.is_finite() || !scroll_px.is_finite() {
            return self;
        }
        let center = center.clamp(self.lo, self.hi);
        let full = Self::FULL.span();
        let span =
            (self.span() * (-scroll_px * ZOOM_PER_SCROLL_PX).exp()).clamp(MIN_ZOOM_DECADES, full);
        let at = (center - self.lo) / self.span();
        // Slide back inside the full span instead of clipping.
        let lo = (center - at * span).min(LOG_MAX - span).max(LOG_MIN);
        Self {
            lo,
            hi: (lo + span).min(LOG_MAX),
        }
    }

    /// The window selected by dragging from `a` to `b` (log10 Hz, any order), or `None` when the
    /// selection is too narrow to be meant.
    pub(crate) fn from_selection(a: f64, b: f64) -> Option<Self> {
        let lo = a.min(b).max(LOG_MIN);
        let hi = a.max(b).min(LOG_MAX);
        (hi - lo > MIN_SELECT_DECADES).then_some(Self { lo, hi })
    }
}

// ── Plot mapping ───────────────────────────────────────────────────────────

/// Maps frequency and gain to unit plot coordinates: x 0 = left, y 0 = top (`+db`).
/// `y_of` and `db_of` are exact inverses, which keeps a dragged node under the pointer while the
/// axis rescales.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlotAxes {
    pub(crate) view: ViewRange,
    /// dB half-range.
    pub(crate) db: f64,
}

impl PlotAxes {
    pub(crate) fn x_of(&self, log_f: f64) -> f64 {
        (log_f - self.view.lo) / self.view.span()
    }

    pub(crate) fn y_of(&self, gain_db: f64) -> f64 {
        (self.db - gain_db) / (2.0 * self.db)
    }

    pub(crate) fn logf_of(&self, x: f64) -> f64 {
        self.view.lo + x * self.view.span()
    }

    pub(crate) fn freq_of(&self, x: f64) -> f64 {
        10f64
            .powf(self.logf_of(x).clamp(LOG_MIN, LOG_MAX))
            .clamp(FREQ_MIN, FREQ_MAX)
    }

    pub(crate) fn db_of(&self, y: f64) -> f64 {
        self.db - y * 2.0 * self.db
    }
}

/// Plot size in pixels, needed only where a pixel distance matters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlotSize {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// A position in unit plot coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct UnitPos {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

/// Whether the gain value has any effect for this band type.
pub(crate) const fn uses_gain(band_type: BandType) -> bool {
    match band_type {
        BandType::Peaking | BandType::LowShelf | BandType::HighShelf => true,
        BandType::LowPass
        | BandType::HighPass
        | BandType::BandPass
        | BandType::Notch
        | BandType::AllPass => false,
    }
}

/// Where a band's handle sits: `(log10 Hz, dB)`. Types without a gain sit on the 0 dB line.
pub(crate) fn node_position(band: &BandState) -> CurvePoint {
    let gain = if uses_gain(band.band_type) {
        band.gain_db
    } else {
        0.0
    };
    (log_freq(band.freq), gain)
}

/// The enabled band whose node is nearest to `pointer`, within [`PICK_RADIUS_PX`].
pub(crate) fn nearest_band(
    bands: &[BandState],
    axes: &PlotAxes,
    size: PlotSize,
    pointer: UnitPos,
) -> Option<usize> {
    bands
        .iter()
        .enumerate()
        .filter(|(_, b)| b.enabled)
        .map(|(i, b)| {
            let (log_f, gain) = node_position(b);
            let dx = (axes.x_of(log_f) - pointer.x) * size.width;
            let dy = (axes.y_of(gain) - pointer.y) * size.height;
            (i, dx.hypot(dy))
        })
        .filter(|&(_, d)| d < PICK_RADIUS_PX)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

// ── dB axis ────────────────────────────────────────────────────────────────

/// The axis stop `(half-range, grid step)` that fits `needed_db`.
pub(crate) fn display_range(needed_db: f64) -> (f64, f64) {
    const STOPS: [(f64, f64); 5] = [
        (DB_RANGE, 6.0),
        (24.0, 8.0),
        (30.0, 10.0),
        (40.0, 10.0),
        (50.0, 10.0),
    ];
    STOPS
        .into_iter()
        .find(|&(range, _)| needed_db <= range * 0.98)
        .unwrap_or((MAX_DB, 20.0))
}

/// Largest deviation the axis must show: the curve, every band node, and `overlay_peak`.
pub(crate) fn peak_deviation(points: &[CurvePoint], bands: &[BandState], overlay_peak: f64) -> f64 {
    points
        .iter()
        .map(|&(_, db)| db.abs())
        .chain(bands.iter().map(|b| node_position(b).1.abs()))
        .fold(overlay_peak.max(0.0), f64::max)
}

/// Hysteresis on the axis stop, so a value on a stop boundary does not make the axis chatter.
pub(crate) fn should_restop(needed_db: f64, current_stop: f64) -> bool {
    needed_db > current_stop * 0.98 || needed_db < current_stop * 0.65
}

/// The auto-ranging dB axis, easing towards the stop that fits the content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DbAxis {
    current: f64,
    target: f64,
    step: f64,
}

impl Default for DbAxis {
    fn default() -> Self {
        Self {
            current: DB_RANGE,
            target: DB_RANGE,
            step: 6.0,
        }
    }
}

impl DbAxis {
    /// Current half-range in dB.
    pub(crate) const fn range(&self) -> f64 {
        self.current
    }

    pub(crate) fn is_animating(&self) -> bool {
        (self.current - self.target).abs() > 1e-9
    }

    /// Choose the stop for `peak_db` (see [`peak_deviation`]) and ease towards it.
    pub(crate) fn advance(&mut self, peak_db: f64, dt: Duration) {
        let needed = peak_db + DB_HEADROOM;
        if should_restop(needed, self.target) {
            (self.target, self.step) = display_range(needed);
        }
        self.current +=
            (self.target - self.current) * (1.0 - (-dt.as_secs_f64() / DB_EASE_TAU).exp());
        if (self.current - self.target).abs() < DB_SNAP {
            self.current = self.target;
        }
    }

    /// Grid line values from bottom to top, 0 dB included.
    pub(crate) fn grid_lines(&self) -> impl Iterator<Item = f64> + use<> {
        let n = (self.current / self.step).floor() as i32;
        let step = self.step;
        (-n..=n).map(move |k| f64::from(k) * step)
    }
}

// ── Frequency axis content ─────────────────────────────────────────────────

/// A named stretch of the spectrum, shaded behind the graph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TonalRegion {
    pub(crate) lo_hz: f64,
    pub(crate) hi_hz: f64,
    pub(crate) label: &'static str,
}

/// Regions covering 20 Hz to 20 kHz without gaps.
pub(crate) const TONAL_REGIONS: [TonalRegion; 7] = {
    const fn region(lo_hz: f64, hi_hz: f64, label: &'static str) -> TonalRegion {
        TonalRegion {
            lo_hz,
            hi_hz,
            label,
        }
    }
    [
        region(20.0, 80.0, "sub bass"),
        region(80.0, 300.0, "mid bass"),
        region(300.0, 1000.0, "lo-mid"),
        region(1000.0, 4000.0, "hi-mid"),
        region(4000.0, 6000.0, "presence"),
        region(6000.0, 10_000.0, "mid treble"),
        region(10_000.0, 20_000.0, "air"),
    ]
};

/// Frequency ticks inside the view as `(log10 Hz, label)`.
pub(crate) fn freq_ticks(view: ViewRange) -> impl Iterator<Item = (f64, &'static str)> {
    const TICKS: [(f64, &str); 19] = [
        (20.0, "20"),
        (30.0, "30"),
        (50.0, "50"),
        (80.0, "80"),
        (100.0, "100"),
        (150.0, "150"),
        (200.0, "200"),
        (300.0, "300"),
        (500.0, "500"),
        (800.0, "800"),
        (1000.0, "1k"),
        (1500.0, "1.5k"),
        (2000.0, "2k"),
        (3000.0, "3k"),
        (5000.0, "5k"),
        (8000.0, "8k"),
        (10_000.0, "10k"),
        (15_000.0, "15k"),
        (20_000.0, "20k"),
    ];
    TICKS
        .into_iter()
        .map(|(hz, label)| (hz.log10(), label))
        // LOG_MIN and LOG_MAX are rounded, so the end ticks need a little slack.
        .filter(move |&(lf, _)| lf >= view.lo - 1e-6 && lf <= view.hi + 1e-6)
}

// ── Spectrum ───────────────────────────────────────────────────────────────

/// One analyser column in unit coordinates, rising from the plot bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SpectrumBar {
    pub(crate) x0: f64,
    pub(crate) x1: f64,
    pub(crate) height: f64,
    /// Envelope level 0..1, for the colour.
    pub(crate) level: f32,
}

/// Fast-attack, slow-decay envelope over the daemon's spectrum bins.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SpectrumEnvelope {
    levels: Vec<f32>,
}

impl SpectrumEnvelope {
    pub(crate) fn advance(&mut self, bins: &[f32], dt: Duration) {
        if self.levels.len() != bins.len() {
            self.levels = vec![0.0; bins.len()];
        }
        let dt = dt.as_secs_f32().min(SPECTRUM_MAX_DT);
        for (level, &raw) in self.levels.iter_mut().zip(bins) {
            let target = if raw.is_finite() {
                raw.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let tau = if target > *level {
                SPECTRUM_ATTACK_TAU
            } else {
                SPECTRUM_DECAY_TAU
            };
            *level += (target - *level) * (1.0 - (-dt / tau).exp());
        }
    }

    /// The columns inside the view, clipped to it. A faint body stays in silence.
    pub(crate) fn bars(&self, view: ViewRange) -> impl Iterator<Item = SpectrumBar> {
        const MIN_BODY: f64 = 0.016;
        let axes = PlotAxes { view, db: DB_RANGE };
        let width = ViewRange::FULL.span() / self.levels.len().max(1) as f64;
        self.levels
            .iter()
            .enumerate()
            .map(move |(i, &level)| SpectrumBar {
                x0: axes.x_of(LOG_MIN + i as f64 * width).max(0.0),
                x1: axes.x_of(LOG_MIN + (i + 1) as f64 * width).min(1.0),
                height: (f64::from(level) * 0.90 + MIN_BODY).min(1.0),
                level,
            })
            .filter(|bar| bar.x1 > bar.x0)
    }
}

// ── Response ───────────────────────────────────────────────────────────────

/// The magnitude response of a set of bands, from the same filter cascade the daemon runs.
/// Coefficients are computed once, so sampling it many times is cheap. Mid/Side scope and
/// dynamics are not reflected.
#[derive(Debug, Clone, Default)]
pub(crate) struct Response {
    /// Of the bands with a gain.
    shaping: Vec<BiquadCoeffs>,
    /// Of the pass, notch and all-pass filters.
    filters: Vec<BiquadCoeffs>,
    /// Where each band sits, in Hz.
    centres: Vec<f64>,
    sample_rate: f64,
}

impl Response {
    /// All enabled bands.
    pub(crate) fn of(bands: &[BandState], sample_rate: f64) -> Self {
        Self::cascade(bands.iter().filter(|b| b.enabled), sample_rate)
    }

    /// The enabled bands that act on `channel`.
    pub(crate) fn of_channel(bands: &[BandState], channel: usize, sample_rate: f64) -> Self {
        Self::cascade(
            bands
                .iter()
                .filter(|b| b.enabled && b.channels.contains(channel)),
            sample_rate,
        )
    }

    fn cascade<'a>(bands: impl Iterator<Item = &'a BandState>, sample_rate: f64) -> Self {
        let mut out = Self {
            sample_rate,
            ..Self::default()
        };
        for b in bands {
            // A band at or above Nyquist does not build; the daemon holds it inert as well.
            let Ok(filter) = ApoFilter::builder()
                .filter_type(b.band_type.into())
                .freq(b.freq)
                .gain_db(b.gain_db)
                .q(b.q)
                .slope_db_oct(b.slope_db_oct)
                .channels(1)
                .sample_rate(sample_rate)
                .build()
            else {
                continue;
            };
            let sections = if uses_gain(b.band_type) {
                &mut out.shaping
            } else {
                &mut out.filters
            };
            sections.extend(filter.sections().copied());
            out.centres.push(b.freq);
        }
        out
    }

    /// Gain in dB at `hz`.
    pub(crate) fn db_at(&self, hz: f64) -> f64 {
        self.sum_db(self.shaping.iter().chain(&self.filters), hz)
    }

    fn sum_db<'a>(&self, sections: impl Iterator<Item = &'a BiquadCoeffs>, hz: f64) -> f64 {
        // Hold the value at Nyquist above it: the formula would mirror the curve back.
        let w = (std::f64::consts::TAU * hz / self.sample_rate).min(std::f64::consts::PI);
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let power = |b0: f64, b1: f64, b2: f64| {
            let re = b0 + b1 * c1 + b2 * c2;
            let im = b1 * s1 + b2 * s2;
            (re * re + im * im).max(MIN_POWER)
        };
        sections
            .map(|c| 10.0 * (power(c.b0, c.b1, c.b2) / power(1.0, c.a1, c.a2)).log10())
            .sum()
    }

    /// The highest gain in dB anywhere from 0 Hz to half the sample rate: all the output can
    /// carry, which is more than the graph shows on both sides.
    pub(crate) fn peak_db(&self) -> f64 {
        // As fine as `trace` looks for a peak on the graph.
        const PER_DECADE: f64 = 340.0;
        let top = (self.sample_rate / 2.0).max(1.0).log10();
        let steps = (top * PER_DECADE).ceil().max(1.0);
        (0..=steps as usize)
            .map(|i| 10f64.powf(top * i as f64 / steps))
            .chain(self.centres.iter().copied())
            .chain([0.0])
            .map(|hz| self.db_at(hz))
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// `n` log-spaced points over `view`, clamped to ±[`MAX_DB`]. A slope is drawn where it
    /// is, and only a peak or dip that falls between two points is moved onto them.
    pub(crate) fn trace(&self, view: ViewRange, n: usize) -> Vec<CurvePoint> {
        let step = view.span() / (n.max(2) - 1) as f64;
        log_grid(view, n)
            .map(|log_f| {
                let around @ [_, _, _, centre, _, _, _] =
                    [-0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75]
                        .map(|s| self.db_at(10f64.powf(log_f + s * step)));
                let db = around
                    .windows(3)
                    .filter_map(|w| match w {
                        [a, b, c] if (b - a) * (c - b) < 0.0 => Some(*b),
                        _ => None,
                    })
                    .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .unwrap_or(centre);
                (log_f, db.clamp(-MAX_DB, MAX_DB))
            })
            .collect()
    }

    /// Mean level over the audible band, for comparing shapes. Pass filters do not count: the
    /// depth of a stop band says nothing about the level of what passes.
    pub(crate) fn mean_db(&self) -> f64 {
        const N: usize = 96;
        log_grid(ViewRange::FULL, N)
            .map(|log_f| self.sum_db(self.shaping.iter(), 10f64.powf(log_f)))
            .sum::<f64>()
            / N as f64
    }

    /// How much louder or quieter this response makes music, roughly: the power average over
    /// 50 Hz to 10 kHz with equal energy per octave.
    pub(crate) fn loudness_db(&self) -> f64 {
        const N: usize = 256;
        const RANGE: ViewRange = ViewRange {
            lo: 1.698_970_004,
            hi: 4.0,
        };
        let power = log_grid(RANGE, N)
            .map(|log_f| 10f64.powf(self.db_at(10f64.powf(log_f)) / 10.0))
            .sum::<f64>()
            / N as f64;
        10.0 * power.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resonance_ipc::{BandScope, ChannelMask};

    const RATE: f64 = 48_000.0;
    /// High enough that bilinear warping does not disturb the slope checks.
    const FINE_RATE: f64 = 384_000.0;

    fn band(band_type: BandType, freq: f64, gain_db: f64, q: f64) -> BandState {
        BandState {
            band_type,
            freq,
            gain_db,
            q,
            enabled: true,
            channels: ChannelMask::ALL,
            slope_db_oct: 12,
            scope: BandScope::Stereo,
            dynamics: None,
        }
    }

    fn sloped(band_type: BandType, freq: f64, gain_db: f64, slope: u8) -> BandState {
        BandState {
            slope_db_oct: slope,
            ..band(band_type, freq, gain_db, std::f64::consts::FRAC_1_SQRT_2)
        }
    }

    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "{a} is not within {tol} of {b}");
    }

    fn frames(n: u32) -> Duration {
        Duration::from_micros(6944) * n
    }

    #[test]
    fn peak_gain_at_fc_for_any_q() {
        for q in [0.5, 1.0, 4.0, 8.0] {
            let r = Response::of(&[band(BandType::Peaking, 1000.0, 12.0, q)], RATE);
            near(r.db_at(1000.0), 12.0, 1e-6);
        }
    }

    #[test]
    fn pass_filters_are_3_db_down_at_fc_for_every_slope() {
        for slope in [12, 24, 48] {
            for t in [BandType::LowPass, BandType::HighPass] {
                let r = Response::of(&[sloped(t, 1000.0, 0.0, slope)], RATE);
                near(r.db_at(1000.0), -3.0103, 0.01);
            }
        }
    }

    #[test]
    fn pass_filter_attenuation_one_octave_out_follows_the_slope() {
        for (slope, expected) in [(12, -12.30), (24, -24.10), (48, -48.16)] {
            let lp = Response::of(&[sloped(BandType::LowPass, 1000.0, 0.0, slope)], FINE_RATE);
            near(lp.db_at(2000.0), expected, 0.05);
            let hp = Response::of(&[sloped(BandType::HighPass, 1000.0, 0.0, slope)], FINE_RATE);
            near(hp.db_at(500.0), expected, 0.05);
        }
    }

    #[test]
    fn steeper_shelves_keep_their_gain_and_narrow_the_transition() {
        let low = |slope| Response::of(&[sloped(BandType::LowShelf, 200.0, 12.0, slope)], RATE);
        for slope in [12, 24, 48] {
            near(low(slope).db_at(20.0), 12.0, 0.1);
            near(low(slope).db_at(200.0), 6.0, 0.01);
            near(low(slope).db_at(10_000.0), 0.0, 0.05);
            let high = Response::of(&[sloped(BandType::HighShelf, 2000.0, -8.0, slope)], RATE);
            near(high.db_at(2000.0), -4.0, 0.01);
        }
        assert!(low(12).db_at(400.0) > low(24).db_at(400.0));
    }

    #[test]
    fn response_adds_enabled_bands_and_skips_the_rest() {
        let off = BandState {
            enabled: false,
            ..band(BandType::Peaking, 1000.0, 9.0, 1.0)
        };
        let above_nyquist = band(BandType::Peaking, 30_000.0, 9.0, 1.0);
        let on = band(BandType::Peaking, 1000.0, 3.0, 1.0);
        let r = Response::of(&[on.clone(), on, off.clone(), above_nyquist], RATE);
        near(r.db_at(1000.0), 6.0, 1e-6);
        near(Response::of(&[], RATE).db_at(1000.0), 0.0, 1e-12);
    }

    #[test]
    fn loudness_averages_power_over_the_music_range() {
        near(Response::default().loudness_db(), 0.0, 1e-9);
        // A shelf far above the range lifts all of it evenly.
        let even = band(BandType::LowShelf, 20_000.0, 6.0, 0.7);
        near(Response::of(&[even], FINE_RATE).loudness_db(), 6.0, 0.2);
        // Half the octaves at +10 dB: 10 * log10((10 + 1) / 2).
        let half = sloped(BandType::LowShelf, 707.1, 10.0, 48);
        near(Response::of(&[half], FINE_RATE).loudness_db(), 7.4, 0.2);
        let outside = band(BandType::Peaking, 20.0, 12.0, 8.0);
        near(Response::of(&[outside], RATE).loudness_db(), 0.0, 0.05);
    }

    #[test]
    fn a_pass_filter_does_not_change_the_mean_level() {
        let shape = band(BandType::LowShelf, 200.0, 6.0, 0.7);
        let cut = sloped(BandType::HighPass, 254.0, 0.0, 24);
        let plain = Response::of(std::slice::from_ref(&shape), RATE);
        let filtered = Response::of(&[cut, shape], RATE);
        assert!(plain.mean_db() > 1.0);
        near(filtered.mean_db(), plain.mean_db(), 1e-9);
        assert!(filtered.db_at(50.0) < -40.0);
    }

    #[test]
    fn channel_response_follows_the_mask() {
        let left = BandState {
            channels: ChannelMask::single(0),
            ..band(BandType::Peaking, 1000.0, 5.0, 1.0)
        };
        let all = band(BandType::Peaking, 1000.0, 2.0, 1.0);
        let bands = [left, all];
        near(
            Response::of_channel(&bands, 0, RATE).db_at(1000.0),
            7.0,
            1e-6,
        );
        near(
            Response::of_channel(&bands, 1, RATE).db_at(1000.0),
            2.0,
            1e-6,
        );
    }

    #[test]
    fn matches_the_shared_evaluator_for_plain_bands() {
        let bands = [
            band(BandType::Peaking, 300.0, 5.0, 2.0),
            band(BandType::HighShelf, 5000.0, -4.0, 0.7),
            band(BandType::BandPass, 900.0, 0.0, 0.3),
        ];
        for hz in [30.0, 300.0, 4000.0, 15_000.0] {
            near(
                Response::of(&bands, RATE).db_at(hz),
                resonance_ipc::fr::response_db(&bands, hz, RATE),
                1e-6,
            );
        }
    }

    #[test]
    fn sampling_covers_the_view_keeps_narrow_peaks_and_stays_finite() {
        let narrow = Response::of(&[band(BandType::Peaking, 1000.0, 12.0, 30.0)], RATE);
        let pts = narrow.trace(ViewRange::FULL, 240);
        assert_eq!(pts.len(), 240);
        near(pts[0].0, LOG_MIN, 1e-9);
        near(pts[239].0, LOG_MAX, 1e-9);
        assert!(pts.iter().any(|&(_, db)| db > 11.0));

        let notch = Response::of(&[band(BandType::Notch, 1000.0, 0.0, 1.0)], RATE);
        assert!(notch.db_at(1000.0).is_finite());
        assert!(
            notch
                .trace(ViewRange::FULL, 0)
                .iter()
                .all(|p| p.1.abs() <= MAX_DB)
        );
    }

    #[test]
    fn a_trace_is_the_response_on_slopes() {
        let bands = [
            band(BandType::LowShelf, 105.0, 6.0, 0.7),
            band(BandType::Peaking, 180.0, -3.0, 0.6),
            sloped(BandType::HighShelf, 4000.0, -9.0, 24),
        ];
        let broad = Response::of(&bands, RATE);
        let worst = |points: Vec<CurvePoint>| {
            points
                .iter()
                .map(|&(log_f, db)| (db - broad.db_at(10f64.powf(log_f))).abs())
                .fold(0.0, f64::max)
        };
        // No step where the curves cross 0 dB.
        assert!(worst(broad.trace(ViewRange::FULL, 240)) < 0.02);
    }

    fn axes() -> PlotAxes {
        PlotAxes {
            view: ViewRange::FULL,
            db: 18.0,
        }
    }

    #[test]
    fn axes_map_edges_and_invert() {
        let a = axes();
        near(a.x_of(LOG_MIN), 0.0, 1e-12);
        near(a.x_of(LOG_MAX), 1.0, 1e-12);
        near(a.y_of(18.0), 0.0, 1e-12);
        near(a.y_of(0.0), 0.5, 1e-12);
        for v in [-18.0, -6.0, 0.0, 7.5, 18.0] {
            near(a.db_of(a.y_of(v)), v, 1e-9);
        }
        for v in [LOG_MIN, 2.7, LOG_MAX] {
            near(a.logf_of(a.x_of(v)), v, 1e-9);
        }
        near(a.freq_of(-1.0), 20.0, 1e-9);
        near(a.freq_of(2.0), 20_000.0, 0.01);
    }

    #[test]
    fn wheel_zoom_keeps_the_pointer_and_stays_in_bounds() {
        let v = ViewRange::FULL.zoomed_at(3.0, 400.0);
        assert!(v.is_zoomed());
        let at = |v: ViewRange| (3.0 - v.lo()) / v.span();
        near(at(v), at(ViewRange::FULL), 1e-9);

        near(
            ViewRange::FULL.zoomed_at(3.0, 1e6).span(),
            MIN_ZOOM_DECADES,
            1e-9,
        );
        // Zooming out from a window at the edge slides it instead of clipping it.
        let edge = ViewRange::FULL.zoomed_at(LOG_MIN, 1000.0);
        let out = edge.zoomed_at(edge.hi(), -200.0);
        near(out.lo(), LOG_MIN, 1e-12);
        near(out.span(), edge.span() * 0.3f64.exp(), 1e-9);
        assert!(!v.zoomed_at(3.0, -1e6).is_zoomed());
        assert_eq!(v.zoomed_at(f64::NAN, 10.0), v);
    }

    #[test]
    fn box_zoom_orders_clamps_and_ignores_slips() {
        let v = ViewRange::from_selection(3.3, 2.0).unwrap();
        near(v.lo(), 2.0, 1e-12);
        near(v.hi(), 3.3, 1e-12);
        near(v.hz().0, 100.0, 1e-9);
        assert_eq!(ViewRange::from_selection(-1.0, 9.0), Some(ViewRange::FULL));
        assert_eq!(ViewRange::from_selection(2.0, 2.04), None);
    }

    #[test]
    fn nodes_without_gain_sit_on_zero() {
        near(
            node_position(&band(BandType::LowPass, 50.0, 9.0, 1.0)).1,
            0.0,
            1e-12,
        );
        near(
            node_position(&band(BandType::LowShelf, 50.0, 9.0, 1.0)).1,
            9.0,
            1e-12,
        );
        near(
            node_position(&band(BandType::Peaking, 5.0, 0.0, 1.0)).0,
            20f64.log10(),
            1e-12,
        );
    }

    #[test]
    fn picking_takes_the_nearest_enabled_node_in_reach() {
        let size = PlotSize {
            width: 900.0,
            height: 360.0,
        };
        let mut bands = [
            band(BandType::Peaking, 1000.0, 0.0, 1.0),
            band(BandType::Peaking, 1050.0, 0.0, 1.0),
        ];
        let a = axes();
        let at = |hz: f64, db: f64| UnitPos {
            x: a.x_of(hz.log10()),
            y: a.y_of(db),
        };
        assert_eq!(nearest_band(&bands, &a, size, at(1049.0, 0.0)), Some(1));
        assert_eq!(nearest_band(&bands, &a, size, at(1000.0, 1.3)), Some(0));
        assert_eq!(nearest_band(&bands, &a, size, at(1000.0, 1.5)), None);
        bands[1].enabled = false;
        assert_eq!(nearest_band(&bands, &a, size, at(1049.0, 0.0)), Some(0));
        // Ties keep the lower index.
        let twins = [bands[0].clone(), bands[0].clone()];
        assert_eq!(nearest_band(&twins, &a, size, at(1000.0, 0.0)), Some(0));
    }

    #[test]
    fn display_range_grows_through_the_stops() {
        assert_eq!(display_range(5.0), (18.0, 6.0));
        assert_eq!(display_range(18.0), (24.0, 8.0));
        assert_eq!(display_range(29.0), (30.0, 10.0));
        assert_eq!(display_range(500.0), (60.0, 20.0));
    }

    #[test]
    fn peak_deviation_takes_the_loudest_source_and_ignores_unused_gain() {
        let pts = [(2.0, 3.0), (3.0, -4.0)];
        let bands = [
            band(BandType::Peaking, 1000.0, 9.0, 1.0),
            band(BandType::HighPass, 30.0, 40.0, 1.0),
        ];
        near(peak_deviation(&pts, &bands, 0.0), 9.0, 1e-12);
        near(peak_deviation(&pts, &bands, 12.5), 12.5, 1e-12);
        near(peak_deviation(&pts, &[], 0.0), 4.0, 1e-12);
        near(peak_deviation(&[], &[], 0.0), 0.0, 1e-12);
    }

    #[test]
    fn restop_has_a_dead_band() {
        assert!(!should_restop(18.0 * 0.80, 18.0));
        assert!(should_restop(18.0 * 0.99, 18.0));
        assert!(should_restop(18.0 * 0.50, 18.0));
    }

    #[test]
    fn axis_easing_does_not_depend_on_the_frame_rate() {
        let mut fast = DbAxis::default();
        let mut slow = DbAxis::default();
        for _ in 0..8 {
            fast.advance(30.0, frames(1));
        }
        slow.advance(30.0, frames(8));
        near(fast.range(), slow.range(), 1e-9);
        assert!(fast.is_animating());

        let mut one = DbAxis::default();
        one.advance(30.0, frames(1));
        // First frame covers 20 % of the way from 18 to 40, as before.
        near(one.range(), 18.0 + 22.0 * 0.2, 0.05);

        fast.advance(30.0, frames(1000));
        assert!(!fast.is_animating());
        near(fast.range(), 40.0, 1e-12);
        assert_eq!(
            fast.grid_lines().collect::<Vec<_>>(),
            [-40.0, -30.0, -20.0, -10.0, 0.0, 10.0, 20.0, 30.0, 40.0]
        );
    }

    #[test]
    fn regions_are_contiguous() {
        near(TONAL_REGIONS[0].lo_hz, 20.0, 1e-12);
        near(TONAL_REGIONS[6].hi_hz, 20_000.0, 1e-12);
        assert!(
            TONAL_REGIONS
                .windows(2)
                .all(|w| (w[0].hi_hz - w[1].lo_hz).abs() < 1e-9)
        );
    }

    #[test]
    fn ticks_follow_the_view() {
        let full: Vec<_> = freq_ticks(ViewRange::FULL).map(|t| t.1).collect();
        assert_eq!(full.len(), 19);
        let zoomed = ViewRange::from_selection(2.0, 3.0).unwrap();
        let labels: Vec<_> = freq_ticks(zoomed).map(|t| t.1).collect();
        assert_eq!(labels, ["100", "150", "200", "300", "500", "800", "1k"]);
    }

    #[test]
    fn spectrum_rises_fast_falls_slowly_and_tiles_the_plot() {
        let mut s = SpectrumEnvelope::default();
        assert_eq!(s.bars(ViewRange::FULL).count(), 0);
        s.advance(&[1.0, f32::NAN, 7.0, 0.0], Duration::from_millis(20));
        let up: Vec<_> = s.bars(ViewRange::FULL).collect();
        assert!((up[0].level - 0.632).abs() < 0.01);
        assert!(up[1].level.abs() < 1e-6 && up[1].height > 0.0);
        s.advance(&[0.0; 4], Duration::from_millis(20));
        let down: Vec<_> = s.bars(ViewRange::FULL).collect();
        assert!((down[0].level / up[0].level - 0.905).abs() < 0.01);
        near(down[0].x0, 0.0, 1e-12);
        near(down[3].x1, 1.0, 1e-9);

        let zoomed = ViewRange::from_selection(LOG_MIN, LOG_MIN + 1.0).unwrap();
        let bars: Vec<_> = s.bars(zoomed).collect();
        assert_eq!(bars.len(), 2);
        near(bars[1].x1, 1.0, 1e-9);
    }
}
