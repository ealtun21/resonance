//! Every number format the UI shows. Negative numbers use U+2212.

use resonance_ipc::FxEffectId;

fn typographic(text: &str) -> String {
    text.replace('-', "\u{2212}")
}

/// Signed value with a fixed number of decimals and no unit: `+4.7`, `−3.1`, `+0.0`.
pub(crate) fn signed(value: f64, decimals: usize) -> String {
    let text = format!("{value:+.decimals$}");
    // a tiny negative rounds to "-0.0"
    if text.starts_with('-')
        && !text.contains(|c: char| ('1'..='9').contains(&c))
        && value.is_finite()
    {
        return format!("+{}", text.trim_start_matches('-'));
    }
    typographic(&text)
}

/// `+4.7 dB`
pub(crate) fn gain(db: f64) -> String {
    format!("{} dB", signed(db, 1))
}

/// `41 Hz`, `14.22 kHz`
pub(crate) fn freq(hz: f64) -> String {
    if hz.round() >= 1000.0 {
        format!("{:.2} kHz", hz / 1000.0)
    } else {
        format!("{hz:.0} Hz")
    }
}

/// `285Hz`, `14.2kHz`: chips and file previews.
pub(crate) fn freq_compact(hz: f64) -> String {
    if hz.round() >= 1000.0 {
        format!("{:.1}kHz", hz / 1000.0)
    } else {
        format!("{hz:.0}Hz")
    }
}

/// Graph axis labels: `50`, `1k`, `1.5k`, `20k`.
pub(crate) fn freq_axis(hz: f64) -> String {
    if hz < 1000.0 {
        return format!("{hz:.0}");
    }
    let khz = (hz / 100.0).round() / 10.0;
    format!("{khz}k")
}

/// `0.55`
pub(crate) fn q(value: f64) -> String {
    format!("{value:.2}")
}

/// Signed percentage: `+72%`, `−50%`, `0%`.
pub(crate) fn percent(fraction: f64) -> String {
    match signed(fraction * 100.0, 0).as_str() {
        "+0" => "0%".to_owned(),
        value => format!("{value}%"),
    }
}

/// An effect's amount: only a two-way effect carries a sign.
pub(crate) fn effect_amount(effect: FxEffectId, amount: f64) -> String {
    if effect.is_bipolar() {
        percent(amount)
    } else {
        volume(amount)
    }
}

/// Volume: `85%`.
pub(crate) fn volume(fraction: f64) -> String {
    format!("{:.0}%", fraction * 100.0)
}

/// Linear level as whole dB: `−7 dB`, `−inf dB`. Padded so meters do not shift.
pub(crate) fn level(linear: f32) -> String {
    let db = if linear <= 1e-6 {
        "\u{2212}inf".to_owned()
    } else {
        signed(f64::from(20.0 * linear.log10()), 0)
    };
    format!("{db:>4} dB")
}

/// DSP load, padded to a constant width: `  1%`.
pub(crate) fn load(fraction: f32) -> String {
    format!("{:>3.0}%", fraction * 100.0)
}

/// Added delay: `+341.3 ms`.
pub(crate) fn latency_ms(ms: f64) -> String {
    format!("{} ms", signed(ms, 1))
}

/// Frames at `rate` in milliseconds.
pub(crate) fn frames_to_ms(frames: usize, rate: f64) -> f64 {
    frames as f64 / rate.max(1.0) * 1000.0
}

/// Status bar rate: `96.0k`, or `44.1k→48.0k` while the capture side is resampled.
pub(crate) fn rate_short(capture: f64, dsp: f64) -> String {
    let khz = |hz: f64| format!("{:.1}k", hz / 1000.0);
    if (capture - dsp).abs() > 1.0 {
        format!("{}→{}", khz(capture), khz(dsp))
    } else {
        khz(dsp)
    }
}

/// `96 000 Hz`
pub(crate) fn rate_long(hz: f64) -> String {
    format!("{} Hz", grouped(hz.max(0.0).round() as u64))
}

/// Thousands separated by spaces: `65 536`.
pub(crate) fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_use_a_real_minus_and_never_show_negative_zero() {
        assert_eq!(gain(4.7), "+4.7 dB");
        assert_eq!(gain(-3.1), "\u{2212}3.1 dB");
        assert_eq!(gain(0.0), "+0.0 dB");
        assert_eq!(gain(-0.04), "+0.0 dB");
        assert_eq!(gain(-10.0), "\u{2212}10.0 dB");
    }

    #[test]
    fn frequencies_switch_to_khz_at_the_rounded_thousand() {
        assert_eq!(freq(41.0), "41 Hz");
        assert_eq!(freq(14_216.0), "14.22 kHz");
        assert_eq!(freq(999.4), "999 Hz");
        assert_eq!(freq(999.7), "1.00 kHz");
        assert_eq!(freq_compact(285.0), "285Hz");
        assert_eq!(freq_compact(1000.0), "1.0kHz");
        let axis = [20.0, 800.0, 1000.0, 1500.0, 20_000.0].map(freq_axis);
        assert_eq!(axis, ["20", "800", "1k", "1.5k", "20k"]);
    }

    #[test]
    fn percentages_and_q() {
        assert_eq!(percent(0.72), "+72%");
        assert_eq!(percent(-0.5), "\u{2212}50%");
        assert_eq!(percent(-0.001), "0%");
        assert_eq!(effect_amount(FxEffectId::Fidelity, 0.7), "70%");
        assert_eq!(effect_amount(FxEffectId::Bass, 0.5), "+50%");
        assert_eq!(effect_amount(FxEffectId::Surround, 0.0), "0%");
        assert_eq!(volume(0.851), "85%");
        assert_eq!(q(0.55), "0.55");
        assert_eq!(load(0.014), "  1%");
    }

    #[test]
    fn levels_keep_a_constant_width() {
        assert_eq!(level(0.0), "\u{2212}inf dB");
        assert_eq!(level(1.0), "  +0 dB");
        assert_eq!(level(0.1), " \u{2212}20 dB");
        assert_eq!(level(0.1).chars().count(), level(0.0).chars().count());
    }

    #[test]
    fn rates_latency_and_grouping() {
        assert_eq!(rate_short(96_000.0, 96_000.0), "96.0k");
        assert_eq!(rate_short(44_100.0, 48_000.0), "44.1k→48.0k");
        assert_eq!(rate_long(96_000.0), "96 000 Hz");
        assert_eq!(latency_ms(341.33), "+341.3 ms");
        assert!((frames_to_ms(480, 48_000.0) - 10.0).abs() < 1e-9);
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(65_536), "65 536");
        assert_eq!(grouped(1_234_567), "1 234 567");
    }
}
