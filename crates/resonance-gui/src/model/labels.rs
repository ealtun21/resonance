//! Pure text and naming helpers shared by the pages.

use super::format;
use resonance_ipc::{ChannelMask, tray};

/// The key that goes with a letter in a shortcut, as people read it.
pub(crate) const MODIFIER: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DevicePresence {
    /// The daemon is feeding this device now.
    Active,
    Present,
    /// Remembered, not connected.
    Absent,
}

/// Advanced features that can be hidden while still doing something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdvancedFeature {
    Dither,
    Convolution,
    Slope,
    Scope,
    Dynamics,
    Channels,
}

impl AdvancedFeature {
    pub(crate) const fn short(self) -> &'static str {
        match self {
            Self::Dither => "dither",
            Self::Convolution => "ir",
            Self::Slope => "slope",
            Self::Scope => "scope",
            Self::Dynamics => "dyn",
            Self::Channels => "channels",
        }
    }
}

/// Status bar text naming hidden but active features.
pub(crate) fn advanced_hint_label(active: &[AdvancedFeature]) -> Option<String> {
    (!active.is_empty()).then(|| {
        let names: Vec<_> = active.iter().map(|f| f.short()).collect();
        format!("adv: {}", names.join(" "))
    })
}

/// Best-effort transport of a sink, guessed from its node name.
pub(crate) fn device_transport(node: &str) -> &'static str {
    let node = node.to_ascii_lowercase();
    let has = |hints: &[&str]| hints.iter().any(|h| node.contains(h));
    if has(&["bluez", "blue", "a2dp"]) {
        "Bluetooth"
    } else if has(&["usb"]) {
        "USB"
    } else if has(&["hdmi"]) {
        "HDMI"
    } else if has(&["analog", "pci", "built"]) {
        "Analog"
    } else {
        "Output"
    }
}

pub(crate) fn device_sub_line(node: &str, presence: DevicePresence, sample_rate: f64) -> String {
    let transport = device_transport(node);
    match presence {
        DevicePresence::Active => format!("{transport} · {:.1} kHz", sample_rate / 1000.0),
        DevicePresence::Present => transport.to_owned(),
        DevicePresence::Absent => format!("{transport} · disconnected"),
    }
}

/// `2 ch`, or `2 → 6 ch` when routing changes the width. `out` is 0 when unset.
pub(crate) fn channel_count_label(channels: usize, out: usize) -> String {
    if out != 0 && out != channels {
        format!("{channels} → {out} ch")
    } else {
        format!("{channels} ch")
    }
}

/// A band's channel target: `all`, `none`, `FL`, `FL FR`, `FL +2`.
pub(crate) fn channel_tag(mask: ChannelMask, layout: &[String], channels: usize) -> String {
    if mask.is_global(channels) {
        return "all".to_owned();
    }
    let names: Vec<&str> = (0..channels)
        .filter(|&c| mask.contains(c))
        .map(|c| layout.get(c).map_or("?", String::as_str))
        .collect();
    match names.as_slice() {
        [] => "none".to_owned(),
        [_] | [_, _] => names.join(" "),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

/// First free of `X copy`, `X copy 2`, `X copy 3`, ...
pub(crate) fn next_copy_name(base: &str, exists: impl Fn(&str) -> bool) -> String {
    let mut name = format!("{base} copy");
    let mut n = 2_u32;
    while exists(&name) {
        name = format!("{base} copy {n}");
        n += 1;
    }
    name
}

pub(crate) const fn plural_s(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub(crate) fn auto_load_meta(mapped: usize) -> String {
    format!("auto-loads on {mapped} device{}", plural_s(mapped))
}

/// `10 bands · −6.9 dB`
pub(crate) fn bands_meta(bands: usize, preamp_db: f64) -> String {
    format!(
        "{bands} band{} · {}",
        plural_s(bands),
        format::gain(preamp_db)
    )
}

pub(crate) const fn backend_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "WASAPI"
    } else if cfg!(target_os = "macos") {
        "CoreAudio"
    } else {
        "PipeWire"
    }
}

/// Slider position of the tray's recent-presets count; the top position is "All".
pub(crate) fn recent_to_slider(count: usize) -> usize {
    count.min(tray::RECENT_MAX)
}

pub(crate) const fn slider_to_recent(position: usize) -> usize {
    if position >= tray::RECENT_MAX {
        tray::RECENT_ALL
    } else {
        position
    }
}

pub(crate) fn recent_label(count: usize) -> String {
    if count >= tray::RECENT_MAX {
        "All".to_owned()
    } else {
        count.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_label_matches_node_hints() {
        assert_eq!(
            device_transport("bluez_output.AA_BB.a2dp_sink"),
            "Bluetooth"
        );
        assert_eq!(device_transport("alsa_output.usb-Foo"), "USB");
        assert_eq!(device_transport("alsa_output.pci-hdmi-stereo"), "HDMI");
        assert_eq!(device_transport("alsa_output.pci-0000_analog"), "Analog");
        assert_eq!(device_transport("something_built_in"), "Analog");
        assert_eq!(device_transport("mystery_sink"), "Output");
    }

    #[test]
    fn device_sub_line_variants() {
        let line = |presence| device_sub_line("alsa_output.usb-X", presence, 48_000.0);
        assert_eq!(line(DevicePresence::Active), "USB · 48.0 kHz");
        assert_eq!(line(DevicePresence::Present), "USB");
        assert_eq!(line(DevicePresence::Absent), "USB · disconnected");
    }

    #[test]
    fn channel_count_label_shows_remap_only_when_changed() {
        assert_eq!(channel_count_label(2, 0), "2 ch");
        assert_eq!(channel_count_label(2, 2), "2 ch");
        assert_eq!(channel_count_label(2, 6), "2 → 6 ch");
        assert_eq!(channel_count_label(6, 2), "6 → 2 ch");
    }

    #[test]
    fn channel_tag_variants() {
        let layout: Vec<String> = ["FL", "FR", "FC", "LFE"].map(String::from).to_vec();
        let tag = |mask| channel_tag(mask, &layout, 4);
        assert_eq!(tag(ChannelMask::ALL), "all");
        assert_eq!(tag(ChannelMask::from_indices(0..4)), "all");
        assert_eq!(tag(ChannelMask::NONE), "none");
        assert_eq!(tag(ChannelMask::single(0)), "FL");
        assert_eq!(tag(ChannelMask::from_indices([0, 1])), "FL FR");
        assert_eq!(tag(ChannelMask::from_indices([0, 2, 3])), "FL +2");
        assert_eq!(channel_tag(ChannelMask::single(1), &["FL".into()], 2), "?");
    }

    #[test]
    fn next_copy_name_dedups() {
        let next = |taken: &[&str]| next_copy_name("Vocal", |n| taken.contains(&n));
        assert_eq!(next(&[]), "Vocal copy");
        assert_eq!(next(&["Vocal copy"]), "Vocal copy 2");
        assert_eq!(
            next(&["Vocal copy", "Vocal copy 2", "Vocal copy 3"]),
            "Vocal copy 4"
        );
    }

    #[test]
    fn plural_and_meta_strings() {
        assert_eq!(auto_load_meta(1), "auto-loads on 1 device");
        assert_eq!(auto_load_meta(3), "auto-loads on 3 devices");
        assert_eq!(bands_meta(1, -6.9), "1 band · \u{2212}6.9 dB");
    }

    #[test]
    fn advanced_hint_lists_active_features_in_order() {
        use AdvancedFeature::{Channels, Convolution, Dither, Dynamics, Scope, Slope};
        assert_eq!(advanced_hint_label(&[]), None);
        assert_eq!(
            advanced_hint_label(&[Dither, Scope]).as_deref(),
            Some("adv: dither scope")
        );
        assert_eq!(
            advanced_hint_label(&[Dither, Convolution, Slope, Scope, Dynamics, Channels])
                .as_deref(),
            Some("adv: dither ir slope scope dyn channels")
        );
    }

    #[test]
    fn recent_count_slider_round_trips() {
        assert_eq!(slider_to_recent(20), tray::RECENT_ALL);
        assert_eq!(recent_to_slider(tray::RECENT_ALL), 20);
        assert_eq!(slider_to_recent(8), 8);
        assert_eq!(recent_label(tray::RECENT_ALL), "All");
        assert_eq!(recent_label(8), "8");
    }
}
