//! Sample data for `RESONANCE_DEMO`, so the whole UI renders without a daemon.

use super::profiles::{ProfileSummary, SavedProfile};
use resonance_ipc::{
    AppStream, BandScope, BandState, BandType, ChannelMask, DaemonState, EffectsState, Meters,
    SinkVolume, default_channel_layout,
};
use std::collections::HashMap;

const LOADED: &str = "Reference";
const PROFILES: [&str; 5] = [
    LOADED,
    "Harman 660S",
    "Late Night",
    "Vocal Forward",
    "Bass Heavy",
];

pub(crate) fn profiles() -> Vec<String> {
    PROFILES.map(String::from).to_vec()
}

/// Variations of the demo chain; the loaded one matches it.
pub(crate) fn saved() -> HashMap<String, SavedProfile> {
    (0_u8..)
        .zip(PROFILES)
        .map(|(i, name)| {
            let mut profile = ProfileSummary::from(&state());
            let offset = f64::from(i);
            profile.preamp_db += offset;
            for band in &mut profile.bands {
                band.gain_db *= 1.0 - offset * 0.3;
            }
            (name.to_owned(), SavedProfile::Ready(profile))
        })
        .collect()
}

pub(crate) fn mappings() -> Vec<(String, String)> {
    [
        ("alsa_output.usb-D1", LOADED),
        ("bluez.hd660s", "Harman 660S"),
        ("bluez.wh1000xm5", "Commute"),
    ]
    .map(|(node, profile)| (node.to_owned(), profile.to_owned()))
    .to_vec()
}

pub(crate) fn state() -> DaemonState {
    let band = |band_type, freq, gain_db, q, enabled, channels| BandState {
        band_type,
        freq,
        gain_db,
        q,
        enabled,
        channels,
        slope_db_oct: 12,
        scope: BandScope::Stereo,
        dynamics: None,
    };
    DaemonState {
        enabled: true,
        preamp_db: -10.2,
        eq_enabled: true,
        bands: vec![
            band(BandType::LowShelf, 60.0, 4.5, 0.71, true, ChannelMask::ALL),
            band(BandType::Peaking, 120.0, -2.1, 1.20, true, ChannelMask::ALL),
            band(BandType::Peaking, 280.0, -7.4, 1.40, true, ChannelMask::ALL),
            band(
                BandType::Peaking,
                1000.0,
                3.2,
                1.41,
                true,
                ChannelMask::single(0),
            ),
            band(
                BandType::Peaking,
                3500.0,
                -1.8,
                2.00,
                false,
                ChannelMask::single(1),
            ),
            band(
                BandType::HighShelf,
                9000.0,
                5.8,
                0.71,
                true,
                ChannelMask::ALL,
            ),
        ],
        effects: EffectsState {
            fidelity_intensity: 0.62,
            fidelity_enabled: true,
            ambience_intensity: 0.34,
            ambience_enabled: true,
            surround_intensity: 0.18,
            surround_enabled: false,
            dynamic_boost_intensity: 0.48,
            dynamic_boost_enabled: true,
            bass_intensity: 0.71,
            bass_enabled: true,
            crossfeed_intensity: 0.25,
            crossfeed_enabled: true,
        },
        current_preset: Some("Reference".into()),
        sample_rate: 48000.0,
        capture_rate: 48000.0,
        channels: 2,
        out_channels: 2,
        channel_layout: default_channel_layout(2),
        routing: None,
        // One moment of music, not an even slope: the pictures in the docs show this state.
        spectrum: vec![
            0.38, 0.62, 0.84, 0.78, 0.60, 0.66, 0.52, 0.58, 0.46, 0.50, 0.38, 0.42, 0.30, 0.24,
            0.16, 0.07,
        ],
        active_output: Some("alsa_output.usb-D1".into()),
        mapped_profile: Some("Reference".into()),
        available_sinks: vec![
            "alsa_output.usb-D1".into(),
            "bluez.hd660s".into(),
            "bluez.wh1000xm5".into(),
        ],
        sink_descriptions: vec![
            ("alsa_output.usb-D1".into(), "D1 24-bit DAC".into()),
            ("bluez.hd660s".into(), "Sennheiser HD 660S".into()),
            ("bluez.wh1000xm5".into(), "WH-1000XM5".into()),
        ],
        preferred_output: None,
        meters: Meters {
            in_peak: 0.25,
            out_peak: 0.36,
            in_rms: 0.12,
            out_rms: 0.18,
            clip: false,
            dsp_load: 0.14,
            dsp_frame_us: 140,
        },
        apps: vec![
            AppStream {
                key: "firefox.41".into(),
                display_name: "Firefox".into(),
                pid: Some(4141),
                volume: 1.0,
                muted: false,
                active: true,
            },
            AppStream {
                key: "spotify.88".into(),
                display_name: "Spotify".into(),
                pid: Some(8800),
                volume: 0.7,
                muted: false,
                active: true,
            },
            AppStream {
                key: "discord.12".into(),
                display_name: "Discord".into(),
                pid: Some(1200),
                volume: 1.0,
                muted: true,
                active: false,
            },
        ],
        sinks: vec![
            SinkVolume {
                name: "alsa_output.pci-0000_00_1f.3.analog-stereo".into(),
                description: "Built-in Speakers".into(),
                volume: 0.85,
                muted: false,
            },
            SinkVolume {
                name: "bluez_output.AC_12_2F.1".into(),
                description: "WH-1000XM4".into(),
                volume: 0.6,
                muted: false,
            },
            SinkVolume {
                name: "alsa_output.pci-0000_5c_00.1.hdmi-surround71".into(),
                description:
                    "Radeon High Definition Audio Controller Digital Surround 7.1 (HDMI 3)".into(),
                volume: 1.0,
                muted: false,
            },
        ],
        dither_bits: None,
        convolution: None,
        audition: None,
        phase_mode_linear: false,
        eq_fir_latency_frames: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_data_is_consistent() {
        let state = state();
        assert_eq!(state.current_preset.as_deref(), Some(LOADED));
        assert_eq!(state.channel_layout.len(), state.channels);
        assert_eq!(state.spectrum.len(), 16);
        let saved = saved();
        assert!(profiles().iter().all(|p| saved.contains_key(p)));
        assert_eq!(
            saved[LOADED],
            SavedProfile::Ready(ProfileSummary::from(&state))
        );
    }
}
