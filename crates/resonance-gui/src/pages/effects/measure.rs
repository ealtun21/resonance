//! What an effect does to sound at a given amount, measured on the effect the daemon runs,
//! so that the pictures on the page cannot drift from what is heard.

use resonance_dsp::effects::{
    AmbienceEffect, BassBoostEffect, CrossfeedEffect, DynamicBoostEffect, Effect, FidelityEffect,
    SurroundEffect,
};
use resonance_ipc::FxEffectId;

use crate::curve::{ViewRange, log_grid};
use crate::model::format;

/// The shapes hardly depend on the rate, so one rate keeps the work the same everywhere.
const RATE: f64 = 48_000.0;
/// Long enough for the lowest bass resonance to die out.
const RESPONSE_FRAMES: usize = 8192;
/// Below every limiter, so that a response is the one of quiet sound.
const QUIET: f64 = 1e-6;
const RESPONSE_POINTS: usize = 96;
const BASS_CENTER_HZ: f64 = 90.0;

const ECHO_BINS: usize = 100;
const ECHO_BIN_MS: f64 = 2.0;
const ECHO_FLOOR_DB: f64 = -60.0;

const LEVEL_POINTS: u32 = 49;
const LEVEL_FLOOR_DB: f64 = -48.0;
/// Frames until the limiter has settled on a constant level.
const LEVEL_FRAMES: usize = 600;

/// A curve for `MiniPlot`: x is 0 to 1, y is dB.
type Points = Vec<(f32, f32)>;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plot {
    pub(super) curve: Points,
    /// A dashed line to compare with.
    pub(super) reference: Points,
    pub(super) range_db: (f32, f32),
    pub(super) marks: &'static [(f32, &'static str)],
    pub(super) caption: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Width {
    /// Level of the sides against the centre: 0 is mono, 1 leaves the image alone.
    pub(super) ratio: f64,
    /// `ratio` as a share of the widest setting.
    pub(super) share: f32,
    pub(super) caption: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Picture {
    Plot(Plot),
    Width(Width),
}

const FREQ_MARKS: &[(f32, &str)] = &[(0.233, "100"), (0.566, "1k"), (0.9, "10k")];
const ECHO_MARKS: &[(f32, &str)] = &[(0.25, "50 ms"), (0.5, "100 ms"), (0.75, "150 ms")];
const LEVEL_MARKS: &[(f32, &str)] = &[(0.08, "quiet"), (0.94, "loud")];

/// Measures `effect` at `amount`, as if it were switched on.
pub(super) fn picture(effect: FxEffectId, amount: f64) -> Picture {
    match effect {
        FxEffectId::Fidelity => Picture::Plot(fidelity(amount)),
        FxEffectId::Ambience => Picture::Plot(ambience(amount)),
        FxEffectId::Surround => Picture::Width(surround(amount)),
        FxEffectId::DynamicBoost => Picture::Plot(dynamic_boost(amount)),
        FxEffectId::Bass => Picture::Plot(bass(amount)),
        FxEffectId::Crossfeed => Picture::Plot(crossfeed(amount)),
    }
}

/// Stereo frames through `effect`; returns the left and the right channel.
fn run(mut effect: impl Effect, amount: f64, frames: &[[f64; 2]]) -> (Vec<f64>, Vec<f64>) {
    let mut samples = frames.concat();
    effect.set_enabled(true);
    effect.set_intensity(amount);
    effect.process(&mut samples, 2);
    let (pairs, _) = samples.as_chunks::<2>();
    pairs.iter().map(|[left, right]| (*left, *right)).unzip()
}

/// One frame of sound, then silence.
fn click(first: [f64; 2], frames: usize) -> Vec<[f64; 2]> {
    let mut all = vec![[0.0; 2]; frames];
    if let Some(frame) = all.first_mut() {
        *frame = first;
    }
    all
}

fn db(linear: f64) -> f64 {
    20.0 * linear.abs().max(1e-9).log10()
}

/// The gain in dB at `hz` of what answered a click of [`QUIET`].
fn gain_at(answer: &[f64], hz: f64) -> f64 {
    let (sin, cos) = (std::f64::consts::TAU * hz / RATE).sin_cos();
    let (mut re, mut im) = (0.0, 0.0);
    let (mut c, mut s) = (1.0, 0.0);
    for sample in answer {
        re += sample * c;
        im += sample * s;
        (c, s) = (c * cos - s * sin, s * cos + c * sin);
    }
    db(re.hypot(im) / QUIET)
}

/// The gain over 20 Hz to 20 kHz of what answered a click of [`QUIET`].
fn response(answer: &[f64]) -> Points {
    let view = ViewRange::FULL;
    log_grid(view, RESPONSE_POINTS)
        .map(|log_f| {
            let x = (log_f - view.lo()) / view.span();
            (x as f32, gain_at(answer, 10f64.powf(log_f)) as f32)
        })
        .collect()
}

fn highest(points: &Points) -> f64 {
    points
        .iter()
        .map(|(_, db)| f64::from(*db))
        .fold(f64::NEG_INFINITY, f64::max)
}

fn unless_zero(amount: f64, caption: String) -> String {
    if amount == 0.0 {
        "At 0% it changes nothing.".to_owned()
    } else {
        caption
    }
}

fn fidelity(amount: f64) -> Plot {
    let effect = FidelityEffect::new(2, RATE);
    let (left, _) = run(effect, amount, &click([QUIET; 2], RESPONSE_FRAMES));
    let curve = response(&left);
    let caption = format!(
        "Quiet treble up to {}, loud treble less.",
        format::gain(highest(&curve))
    );
    Plot {
        curve,
        reference: Points::new(),
        range_db: (-4.0, 18.0),
        marks: FREQ_MARKS,
        caption: unless_zero(amount, caption),
    }
}

fn bass(amount: f64) -> Plot {
    let effect = BassBoostEffect::new(2, RATE);
    let (left, _) = run(effect, amount, &click([QUIET; 2], RESPONSE_FRAMES));
    let curve = response(&left);
    let caption = format!(
        "{} around {BASS_CENTER_HZ:.0} Hz.",
        format::gain(gain_at(&left, BASS_CENTER_HZ))
    );
    Plot {
        curve,
        reference: Points::new(),
        range_db: (-18.0, 18.0),
        marks: FREQ_MARKS,
        caption: unless_zero(amount, caption),
    }
}

fn crossfeed(amount: f64) -> Plot {
    let effect = CrossfeedEffect::new(2, RATE);
    let (own, other) = run(effect, amount, &click([QUIET, 0.0], RESPONSE_FRAMES));
    let (own, other) = (response(&own), response(&other));
    let lows = other.first().map_or(0.0, |(_, db)| f64::from(*db));
    Plot {
        caption: unless_zero(
            amount,
            format!(
                "The other ear gets the lows at {}, fading above 700 Hz. Dashed: the same ear.",
                format::gain(lows)
            ),
        ),
        curve: other,
        reference: own,
        range_db: (-42.0, 6.0),
        marks: FREQ_MARKS,
    }
}

fn ambience(amount: f64) -> Plot {
    let per_bin = (ECHO_BIN_MS / 1000.0 * RATE) as usize;
    let effect = AmbienceEffect::new(2, RATE);
    let (left, _) = run(effect, amount, &click([1.0; 2], per_bin * ECHO_BINS));
    let bins: Vec<f64> = left
        .chunks(per_bin)
        .map(|bin| db(bin.iter().fold(0.0, |peak: f64, s| peak.max(s.abs()))))
        .collect();
    let heard = || {
        let echoes = bins.iter().enumerate().skip(1);
        echoes.filter(|(_, level)| **level > ECHO_FLOOR_DB)
    };
    let loudest = heard().map(|(_, level)| *level).max_by(f64::total_cmp);
    let caption = heard().next().zip(loudest).map_or_else(
        || "No echo at this setting.".to_owned(),
        |((bin, _), loudest)| {
            format!(
                "Echoes start after {:.0} ms, the loudest at {}.",
                bin as f64 * ECHO_BIN_MS,
                format::gain(loudest)
            )
        },
    );
    Plot {
        curve: (0_u16..)
            .zip(&bins)
            .map(|(bin, level)| {
                let x = f32::from(bin) / (ECHO_BINS - 1) as f32;
                (x, level.max(ECHO_FLOOR_DB) as f32)
            })
            .collect(),
        reference: Points::new(),
        range_db: (ECHO_FLOOR_DB as f32, 6.0),
        marks: ECHO_MARKS,
        caption: unless_zero(amount, caption),
    }
}

fn dynamic_boost(amount: f64) -> Plot {
    let out = |level_db: f64| {
        let level = 10f64.powf(level_db / 20.0);
        let steady = vec![[level; 2]; LEVEL_FRAMES];
        let (left, _) = run(DynamicBoostEffect::new(RATE), amount, &steady);
        db(left.last().copied().unwrap_or(0.0))
    };
    let at = |step: u32| {
        let x = f64::from(step) / f64::from(LEVEL_POINTS - 1);
        (x, LEVEL_FLOOR_DB * (1.0 - x))
    };
    let caption = format!(
        "Quiet parts {}, peaks stop at {}.",
        format::gain(out(LEVEL_FLOOR_DB) - LEVEL_FLOOR_DB),
        format::gain(out(0.0))
    );
    Plot {
        curve: (0..LEVEL_POINTS)
            .map(at)
            .map(|(x, level)| (x as f32, out(level) as f32))
            .collect(),
        reference: [at(0), at(LEVEL_POINTS - 1)]
            .map(|(x, level)| (x as f32, level as f32))
            .to_vec(),
        range_db: (LEVEL_FLOOR_DB as f32, 6.0),
        marks: LEVEL_MARKS,
        caption: unless_zero(amount, caption),
    }
}

fn surround(amount: f64) -> Width {
    // The gain of the sides and of the centre.
    let gains = |amount: f64| {
        let through = |frame| run(SurroundEffect::new(RATE), amount, &[frame]).0;
        let first = |out: Vec<f64>| out.first().map_or(0.0, |left| left / QUIET);
        (
            first(through([QUIET, -QUIET])),
            first(through([QUIET, QUIET])),
        )
    };
    let ratio = |(sides, centre): (f64, f64)| sides / centre;
    let here = gains(amount);
    let caption = if here.0 <= 0.0 {
        "Both speakers play the same: mono.".to_owned()
    } else {
        format!(
            "Sides {}, centre {}.",
            format::gain(db(here.0)),
            format::gain(db(here.1))
        )
    };
    Width {
        ratio: ratio(here),
        share: (ratio(here) / ratio(gains(1.0))) as f32,
        caption: unless_zero(amount, caption),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plot(effect: FxEffectId, amount: f64) -> Plot {
        match picture(effect, amount) {
            Picture::Plot(plot) => plot,
            Picture::Width(_) => panic!("{effect:?} draws a width"),
        }
    }

    fn width(amount: f64) -> Width {
        surround(amount)
    }

    fn at(points: &Points, hz: f64) -> f32 {
        let x = ((hz / 20.0).log10() / 3.0) as f32;
        points
            .iter()
            .min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
            .unwrap()
            .1
    }

    #[test]
    fn nothing_happens_at_zero() {
        for effect in FxEffectId::ALL {
            match picture(effect, 0.0) {
                Picture::Plot(plot) => assert_eq!(plot.caption, "At 0% it changes nothing."),
                Picture::Width(width) => assert!((width.ratio - 1.0).abs() < 1e-9),
            }
        }
        assert!(highest(&bass(0.0).curve).abs() < 0.01);
    }

    #[test]
    fn bass_is_a_bell_at_90_hz_both_ways() {
        for amount in [1.0, -1.0] {
            let curve = plot(FxEffectId::Bass, amount).curve;
            let peak = f64::from(at(&curve, 90.0));
            assert!((peak - amount * 15.0).abs() < 1.0, "{peak}");
            assert!(at(&curve, 2000.0).abs() < 0.2);
        }
    }

    #[test]
    fn fidelity_lifts_only_the_treble() {
        let curve = plot(FxEffectId::Fidelity, 1.0).curve;
        assert!(at(&curve, 100.0).abs() < 0.2);
        assert!(at(&curve, 15_000.0) > 12.0);
    }

    #[test]
    fn crossfeed_sends_the_lows_across() {
        let curve = plot(FxEffectId::Crossfeed, 1.0).curve;
        // Half of the other channel, mixed down by 1.5: a third.
        assert!((f64::from(at(&curve, 20.0)) - db(1.0 / 3.0)).abs() < 0.1);
        let corner = at(&curve, 20.0) - at(&curve, 700.0);
        assert!((corner - 3.0).abs() < 0.7, "{corner}");
    }

    #[test]
    fn dynamic_boost_lifts_quiet_sound_and_holds_peaks() {
        let plot = plot(FxEffectId::DynamicBoost, 0.5);
        assert_eq!(
            plot.caption,
            "Quiet parts +6.0 dB, peaks stop at \u{2212}0.9 dB."
        );
    }

    #[test]
    fn ambience_echoes_after_the_direct_sound() {
        assert!(
            plot(FxEffectId::Ambience, 1.0)
                .caption
                .starts_with("Echoes start after 24 ms, the loudest at \u{2212}")
        );
        // The daemon bypasses amounts under 12/127.
        assert_eq!(
            plot(FxEffectId::Ambience, 0.05).caption,
            "No echo at this setting."
        );
    }

    #[test]
    fn surround_goes_from_mono_to_wide() {
        assert!(width(-1.0).ratio.abs() < 1e-9);
        assert!((width(0.5).ratio - 2.05 / 0.895).abs() < 1e-6);
        assert!((width(1.0).share - 1.0).abs() < 1e-6);
    }
}
