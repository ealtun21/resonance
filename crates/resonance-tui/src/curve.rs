//! TUI EQ curve helpers. The evaluation core (response, biquad magnitude,
//! log-spaced sampling) lives in the shared `resonance_ipc::fr` module; this
//! module keeps the TUI's fixed full-range sampling + tick set.

use resonance_ipc::BandState;

// Re-export the shared band-marker helper under the name the TUI already uses.
pub(crate) use resonance_ipc::fr::band_marker_x;

/// TUI clamps the displayed curve to ±18 dB (its graph never auto-expands).
const TUI_CLAMP_DB: f64 = 18.0;

/// Sample the curve at `n` log-spaced frequencies across the full 20 Hz–20 kHz
/// range. Returns `(log10(freq), gain_db)` pairs (clamped to ±18 dB).
pub(crate) fn curve_points(bands: &[BandState], sample_rate: f64, n: usize) -> Vec<(f64, f64)> {
    use resonance_ipc::fr::{LOG_MAX, LOG_MIN};
    resonance_ipc::fr::curve_points_range(bands, sample_rate, n, LOG_MIN, LOG_MAX, TUI_CLAMP_DB)
}

/// x-axis ticks: frequency in Hz and its label.
pub(crate) const X_AXIS_TICKS: [(f64, &str); 10] = [
    (20.0, "20"),
    (50.0, "50"),
    (100.0, "100"),
    (200.0, "200"),
    (500.0, "500"),
    (1000.0, "1k"),
    (2000.0, "2k"),
    (5000.0, "5k"),
    (10000.0, "10k"),
    (20000.0, "20k"),
];
